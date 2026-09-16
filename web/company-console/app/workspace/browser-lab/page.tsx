"use client";

import { useEffect, useMemo, useState } from "react";
import {
  BROWSER_AGENT_CAPABILITIES,
  BROWSER_AGENT_LAB_STORAGE_KEY,
  createBrowserAgentLabRun,
  restoreBrowserLabCheckpoint,
  type BrowserLabRun,
} from "@/app/lib/browser-agent-lab";

const DEFAULT_PROMPT =
  "Check a customer issue in a browser-local workspace, draft an action plan, attach evidence, and stop before real company writes.";

function loadRuns(): BrowserLabRun[] {
  const storage = globalThis.window?.localStorage;
  if (!storage) return [];
  try {
    const raw = storage.getItem(BROWSER_AGENT_LAB_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

function saveRuns(runs: BrowserLabRun[]) {
  const storage = globalThis.window?.localStorage;
  if (!storage) return;
  storage.setItem(BROWSER_AGENT_LAB_STORAGE_KEY, JSON.stringify(runs.slice(0, 8)));
}

function statusClass(status: string) {
  if (status === "captured") return "border-emerald-500/30 bg-emerald-400/10 text-foreground";
  if (status === "lab_only") return "border-amber-500/30 bg-amber-300/10 text-foreground";
  return "border-admin-border bg-black/5 text-foreground";
}

export default function BrowserAgentLabPage() {
  const [prompt, setPrompt] = useState(DEFAULT_PROMPT);
  const [runs, setRuns] = useState<BrowserLabRun[]>([]);
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null);

  useEffect(() => {
    const loaded = loadRuns();
    setRuns(loaded);
    setSelectedRunId(loaded[0]?.id ?? null);
  }, []);

  const selectedRun = useMemo(
    () => runs.find((run) => run.id === selectedRunId) ?? runs[0] ?? null,
    [runs, selectedRunId],
  );

  function updateRuns(nextRuns: BrowserLabRun[]) {
    setRuns(nextRuns);
    saveRuns(nextRuns);
  }

  function startRun() {
    const run = createBrowserAgentLabRun(prompt);
    updateRuns([run, ...runs]);
    setSelectedRunId(run.id);
  }

  function restoreCheckpoint(checkpointId: string) {
    if (!selectedRun) return;
    const restored = restoreBrowserLabCheckpoint(selectedRun, checkpointId);
    updateRuns(runs.map((run) => (run.id === restored.id ? restored : run)));
    setSelectedRunId(restored.id);
  }

  function clearLab() {
    updateRuns([]);
    setSelectedRunId(null);
  }

  return (
    <main className="space-y-5" data-testid="browser-agent-lab">
      <section className="rounded-lg border border-admin-border bg-admin-card/70 p-5">
        <div className="flex flex-col gap-4 lg:flex-row lg:items-start lg:justify-between">
          <div className="max-w-3xl">
            <p className="pc-page-eyebrow">Browser runtime</p>
            <h1 className="pc-page-title">Browser Agent Lab</h1>
            <p className="pc-page-desc">
              Run a safe browser-local agent lane with a resumable event log, workspace files, checkpoints, and proof
              receipts before anything is promoted to Company OS.
            </p>
          </div>
          <div className="rounded-md border border-amber-500/30 bg-amber-300/10 px-3 py-2 text-xs text-foreground">
            Lab only: no connector secrets, no company writes, no trust promotion.
          </div>
        </div>
      </section>

      <section
        className="rounded-lg border border-admin-border bg-admin-card/70 p-4"
        data-testid="browser-agent-capabilities"
      >
        <div className="flex flex-wrap items-end justify-between gap-3">
          <div>
            <p className="pc-page-eyebrow">Web engineering loop</p>
            <h2 className="text-base font-semibold text-foreground">Chrome evidence with current platform guidance</h2>
            <p className="mt-1 max-w-3xl text-sm text-muted-foreground">
              Search the modern-web skill, inspect the real page through isolated Chrome DevTools, then attach the
              browser evidence to the Company OS run story.
            </p>
          </div>
          <div className="flex gap-3 text-xs">
            <a
              className="text-[#79b8ff] hover:underline"
              href="https://developer.chrome.com/docs/devtools/agents"
              target="_blank"
              rel="noreferrer"
            >
              DevTools for agents
            </a>
            <a
              className="text-[#79b8ff] hover:underline"
              href="https://developer.chrome.com/docs/modern-web-guidance"
              target="_blank"
              rel="noreferrer"
            >
              Modern Web Guidance
            </a>
          </div>
        </div>
        <div className="mt-4 grid gap-3 lg:grid-cols-3">
          {BROWSER_AGENT_CAPABILITIES.map((capability) => (
            <article key={capability.id} className="rounded-md border border-admin-border bg-black/20 p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="font-mono text-[10px] uppercase tracking-wide text-muted-foreground">
                  {capability.layer}
                </span>
                <span className="rounded border border-[#447baa]/30 bg-[#79b8ff]/10 px-2 py-0.5 font-mono text-[9px] uppercase text-foreground">
                  {capability.status}
                </span>
              </div>
              <h3 className="mt-3 text-sm font-medium text-foreground">{capability.label}</h3>
              <p className="mt-2 text-xs leading-relaxed text-muted-foreground">{capability.detail}</p>
            </article>
          ))}
        </div>
      </section>

      <section className="grid gap-4 xl:grid-cols-[minmax(0,0.9fr)_minmax(0,1.1fr)]">
        <div className="space-y-4">
          <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4">
            <div className="flex items-center justify-between gap-3">
              <div>
                <h2 className="text-base font-semibold text-foreground">Start a browser-local run</h2>
                <p className="mt-1 text-sm text-muted-foreground">
                  This simulates the in-browser workspace and sandbox lane without granting authority to company data.
                </p>
              </div>
            </div>
            <label className="mt-4 block text-xs font-medium text-muted-foreground" htmlFor="browser-lab-prompt">
              Operator intent
            </label>
            <textarea
              id="browser-lab-prompt"
              className="mt-2 min-h-28 w-full resize-y rounded-md border border-admin-border bg-black/20 px-3 py-2 text-sm text-foreground outline-none focus:border-[#79b8ff]"
              value={prompt}
              onChange={(event) => setPrompt(event.target.value)}
            />
            <div className="mt-4 flex flex-wrap gap-2">
              <button
                type="button"
                className="rounded-md bg-primary px-3 py-2 text-sm font-medium text-primary-foreground hover:bg-primary/90"
                onClick={startRun}
                data-testid="browser-agent-lab-start"
              >
                Start lab run
              </button>
              <button
                type="button"
                className="rounded-md border border-admin-border px-3 py-2 text-sm text-foreground hover:bg-white/5"
                onClick={clearLab}
              >
                Clear lab
              </button>
            </div>
          </div>

          <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4">
            <h2 className="text-base font-semibold text-foreground">Recent lab runs</h2>
            <div className="mt-3 space-y-2">
              {runs.length === 0 ? (
                <p className="text-sm text-muted-foreground">No browser lab runs yet.</p>
              ) : (
                runs.map((run) => (
                  <button
                    key={run.id}
                    type="button"
                    className={`w-full rounded-md border p-3 text-left transition-colors ${
                      selectedRun?.id === run.id
                        ? "border-[#79b8ff] bg-[#79b8ff]/10"
                        : "border-admin-border bg-black/10 hover:bg-white/5"
                    }`}
                    onClick={() => setSelectedRunId(run.id)}
                  >
                    <span className="block truncate text-sm font-medium text-foreground">{run.prompt}</span>
                    <span className="mt-1 block font-mono text-[10px] text-muted-foreground">
                      {run.id} · {run.events.length} events
                    </span>
                  </button>
                ))
              )}
            </div>
          </div>
        </div>

        <div className="space-y-4">
          <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4" data-testid="browser-agent-lab-receipts">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <h2 className="text-base font-semibold text-foreground">Proof receipts</h2>
                <p className="mt-1 text-sm text-muted-foreground">
                  Hidden architecture made visible: workspace, stream, checkpoint, policy, reputation, Beads, evidence,
                  learning.
                </p>
              </div>
              <span className="rounded border border-admin-border px-2 py-1 font-mono text-[10px] text-muted-foreground">
                {selectedRun ? `${selectedRun.receipts.length}/8 surfaced` : "0/8 surfaced"}
              </span>
            </div>
            <div className="mt-4 grid gap-2 md:grid-cols-2">
              {(selectedRun?.receipts ?? []).map((receipt) => (
                <div key={receipt.id} className={`rounded-md border p-3 ${statusClass(receipt.status)}`}>
                  <div className="flex items-center justify-between gap-2">
                    <h3 className="truncate text-sm font-medium">{receipt.label}</h3>
                    <span className="shrink-0 font-mono text-[9px] uppercase">{receipt.status}</span>
                  </div>
                  <p className="mt-2 text-[11px] opacity-80">{receipt.detail}</p>
                </div>
              ))}
              {!selectedRun ? <p className="text-sm text-muted-foreground">Start a run to create receipts.</p> : null}
            </div>
          </div>

          <div className="grid gap-4 lg:grid-cols-2">
            <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4">
              <h2 className="text-base font-semibold text-foreground">Workspace files</h2>
              <div className="mt-3 space-y-3">
                {(selectedRun?.files ?? []).map((file) => (
                  <article key={file.path} className="rounded-md border border-admin-border bg-black/20">
                    <div className="border-b border-admin-border px-3 py-2 font-mono text-[10px] text-muted-foreground">
                      {file.path}
                    </div>
                    <pre className="max-h-48 overflow-auto whitespace-pre-wrap p-3 text-[11px] leading-relaxed text-foreground">
                      {file.content}
                    </pre>
                  </article>
                ))}
                {!selectedRun ? <p className="text-sm text-muted-foreground">No workspace files yet.</p> : null}
              </div>
            </div>

            <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4">
              <h2 className="text-base font-semibold text-foreground">Checkpoints</h2>
              <div className="mt-3 space-y-2">
                {(selectedRun?.checkpoints ?? []).map((checkpoint) => (
                  <div key={checkpoint.id} className="rounded-md border border-admin-border bg-black/20 p-3">
                    <p className="text-sm font-medium text-foreground">{checkpoint.label}</p>
                    <p className="mt-1 font-mono text-[10px] text-muted-foreground">{checkpoint.id}</p>
                    <button
                      type="button"
                      className="mt-3 rounded-md border border-admin-border px-2 py-1 text-xs text-foreground hover:bg-white/5"
                      onClick={() => restoreCheckpoint(checkpoint.id)}
                    >
                      Restore checkpoint
                    </button>
                  </div>
                ))}
                {!selectedRun ? <p className="text-sm text-muted-foreground">No checkpoints yet.</p> : null}
              </div>
            </div>
          </div>

          <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4" data-testid="browser-agent-lab-event-log">
            <h2 className="text-base font-semibold text-foreground">Resumable event log</h2>
            <div className="mt-3 space-y-2">
              {(selectedRun?.events ?? []).map((event) => (
                <div key={`${event.seq}-${event.kind}`} className="grid gap-2 rounded-md border border-admin-border bg-black/20 p-3 md:grid-cols-[72px_160px_1fr]">
                  <span className="font-mono text-[10px] text-muted-foreground">seq {event.seq}</span>
                  <span className="font-mono text-[10px] text-[#79b8ff]">{event.kind}</span>
                  <span className="min-w-0 text-sm text-foreground">
                    <span className="font-medium">{event.label}</span>
                    <span className="text-muted-foreground"> · {event.detail}</span>
                  </span>
                </div>
              ))}
              {!selectedRun ? <p className="text-sm text-muted-foreground">No event log yet.</p> : null}
            </div>
          </div>
        </div>
      </section>
    </main>
  );
}

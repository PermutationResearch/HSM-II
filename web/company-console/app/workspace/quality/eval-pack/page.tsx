"use client";

// Per-company eval-pack onboarding (Productization Phase 1, step 3).
//
// Guided catalog only: the scorer dropdown + typed KPI inputs are derived from
// GET /api/company/eval-pack/scorer-catalog, so a customer can never author a
// free-form metric. Writes go through the CRUD endpoints; the DB CHECK is the
// final contamination guard beneath this UI.

import { useCallback, useEffect, useMemo, useState } from "react";
import { Loader2, Plus, Trash2, FileDown, RefreshCw } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { cn } from "@/app/lib/utils";
import { isStringValue } from "@/app/lib/json-value";

type ScorerTemplate = {
  scorer: string;
  purpose: string;
  kpis: Record<string, string>; // field -> type hint ("bool", "int ...", "list[str] ...")
};

type KpiValue = boolean | number | string | string[];
type KpiMap = Record<string, KpiValue>;

type TaskRow = {
  id: string;
  label: string;
  persona: string;
  prompt: string;
  scorer: string;
  kpis: KpiMap;
  threshold: number;
  weight: number;
  enabled: boolean;
};

function fieldKind(typeHint: string): "bool" | "int" | "list" | "text" {
  const t = typeHint.toLowerCase();
  if (t.includes("bool")) return "bool";
  if (t.startsWith("int")) return "int";
  if (t.includes("list[str]")) return "list";
  return "text";
}

function isOptional(typeHint: string): boolean {
  return typeHint.toLowerCase().includes("optional");
}

export default function EvalPackOnboardingPage() {
  const { apiBase, companyId } = useWorkspace();

  const [catalog, setCatalog] = useState<ScorerTemplate[]>([]);
  const [tasks, setTasks] = useState<TaskRow[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // Add-task form state
  const [label, setLabel] = useState("");
  const [persona, setPersona] = useState("");
  const [prompt, setPrompt] = useState("");
  const [scorer, setScorer] = useState("");
  const [threshold, setThreshold] = useState("0.75");
  const [kpiValues, setKpiValues] = useState<Record<string, string | boolean>>({});

  const selectedTemplate = useMemo(
    () => catalog.find((c) => c.scorer === scorer) ?? null,
    [catalog, scorer],
  );

  const loadAll = useCallback(async () => {
    if (!companyId) return;
    setLoading(true);
    setError(null);
    try {
      const [catRes, taskRes] = await Promise.all([
        fetch(`${apiBase}/api/company/eval-pack/scorer-catalog`),
        fetch(`${apiBase}/api/company/companies/${companyId}/eval-pack/tasks`),
      ]);
      if (!catRes.ok) throw new Error(`scorer-catalog ${catRes.status}`);
      if (!taskRes.ok) throw new Error(`tasks ${taskRes.status}`);
      const cat = await catRes.json();
      const tk = await taskRes.json();
      setCatalog(cat.scorers ?? []);
      setTasks(tk.tasks ?? []);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [apiBase, companyId]);

  useEffect(() => {
    loadAll();
  }, [loadAll]);

  function buildKpis() {
    if (!selectedTemplate) return {};
    const out: KpiMap = {};
    for (const [field, hint] of Object.entries(selectedTemplate.kpis)) {
      const kind = fieldKind(hint);
      const raw = kpiValues[field];
      if (kind === "bool") {
        if (raw === true) out[field] = true;
        continue;
      }
      const s = isStringValue(raw) ? raw.trim() : "";
      if (s === "") continue; // skip empties (optional or unset)
      if (kind === "int") {
        const n = Number.parseInt(s, 10);
        if (!Number.isNaN(n)) out[field] = n;
      } else if (kind === "list") {
        out[field] = s
          .split(",")
          .map((x) => x.trim())
          .filter(Boolean);
      } else {
        out[field] = s;
      }
    }
    return out;
  }

  async function addTask() {
    if (!companyId) return;
    setBusy(true);
    setError(null);
    try {
      const res = await fetch(
        `${apiBase}/api/company/companies/${companyId}/eval-pack/tasks`,
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            label: label.trim(),
            persona: persona.trim(),
            prompt: prompt.trim(),
            scorer,
            kpis: buildKpis(),
            threshold: Number.parseFloat(threshold) || 0.75,
          }),
        },
      );
      if (!res.ok) {
        const body = await res.json().catch(() => ({}));
        throw new Error(body.error ? `${body.error}${body.hint ? ` — ${body.hint}` : ""}` : `HTTP ${res.status}`);
      }
      setLabel("");
      setPersona("");
      setPrompt("");
      setScorer("");
      setThreshold("0.75");
      setKpiValues({});
      await loadAll();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function disableTask(taskLabel: string) {
    if (!companyId) return;
    setBusy(true);
    setError(null);
    try {
      const res = await fetch(
        `${apiBase}/api/company/companies/${companyId}/eval-pack/tasks/${encodeURIComponent(taskLabel)}`,
        { method: "DELETE" },
      );
      if (!res.ok) {
        const body = await res.json().catch(() => ({}));
        throw new Error(body.error ?? `HTTP ${res.status}`);
      }
      await loadAll();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  const canAdd =
    !!label.trim() && !!persona.trim() && !!prompt.trim() && !!scorer && !busy;

  if (!companyId) {
    return (
      <div className="p-6 text-sm text-zinc-400">
        Select a company to configure its eval pack.
      </div>
    );
  }

  return (
    <div className="mx-auto max-w-5xl space-y-8 p-6">
      <header className="space-y-1">
        <h1 className="text-xl font-semibold text-zinc-100">Eval Pack</h1>
        <p className="text-sm text-zinc-400">
          Define the business tasks this company&apos;s agents are graded on.
          Scorers are a validated catalog — bad metrics cannot be saved.
        </p>
      </header>

      {error && (
        <div className="rounded-md border border-red-500/30 bg-red-500/10 px-4 py-2 text-sm text-red-300">
          {error}
        </div>
      )}

      {/* Current tasks */}
      <section className="space-y-3">
        <div className="flex items-center justify-between">
          <h2 className="text-sm font-medium text-zinc-300">
            Tasks ({tasks.filter((t) => t.enabled).length} enabled
            {tasks.some((t) => !t.enabled)
              ? `, ${tasks.filter((t) => !t.enabled).length} disabled`
              : ""}
            )
          </h2>
          <div className="flex gap-2">
            <Button variant="outline" size="sm" onClick={loadAll} disabled={loading}>
              {loading ? (
                <Loader2 className="h-4 w-4 animate-spin" />
              ) : (
                <RefreshCw className="h-4 w-4" />
              )}
              Refresh
            </Button>
            <a
              href={`${apiBase}/api/company/companies/${companyId}/eval-pack`}
              target="_blank"
              rel="noreferrer"
            >
              <Button variant="outline" size="sm">
                <FileDown className="h-4 w-4" />
                Pack YAML
              </Button>
            </a>
          </div>
        </div>

        <div className="overflow-hidden rounded-lg border border-zinc-800">
          <table className="w-full text-sm">
            <thead className="bg-zinc-900/60 text-left text-xs uppercase text-zinc-500">
              <tr>
                <th className="px-3 py-2">Label</th>
                <th className="px-3 py-2">Persona</th>
                <th className="px-3 py-2">Scorer</th>
                <th className="px-3 py-2">Threshold</th>
                <th className="px-3 py-2">State</th>
                <th className="px-3 py-2" />
              </tr>
            </thead>
            <tbody>
              {tasks.length === 0 && (
                <tr>
                  <td colSpan={6} className="px-3 py-6 text-center text-zinc-500">
                    No tasks yet. Add one below.
                  </td>
                </tr>
              )}
              {tasks.map((t) => (
                <tr
                  key={t.id}
                  className={cn(
                    "border-t border-zinc-800",
                    !t.enabled && "opacity-40",
                  )}
                >
                  <td className="px-3 py-2 font-mono text-zinc-200">{t.label}</td>
                  <td className="px-3 py-2 text-zinc-300">{t.persona}</td>
                  <td className="px-3 py-2 text-zinc-300">{t.scorer}</td>
                  <td className="px-3 py-2 text-zinc-400">{t.threshold}</td>
                  <td className="px-3 py-2">
                    {t.enabled ? (
                      <span className="text-emerald-400">enabled</span>
                    ) : (
                      <span className="text-zinc-500">disabled</span>
                    )}
                  </td>
                  <td className="px-3 py-2 text-right">
                    {t.enabled && (
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => disableTask(t.label)}
                        disabled={busy}
                      >
                        <Trash2 className="h-4 w-4 text-red-400" />
                      </Button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>

      {/* Add task — guided */}
      <section className="space-y-4 rounded-lg border border-zinc-800 p-4">
        <h2 className="text-sm font-medium text-zinc-300">Add a task</h2>

        <div className="grid grid-cols-2 gap-3">
          <label className="space-y-1 text-xs text-zinc-400">
            <span>Label (stable key)</span>
            <input
              className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-sm text-zinc-100"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder="triage-incident"
            />
          </label>
          <label className="space-y-1 text-xs text-zinc-400">
            <span>Persona (agent slug)</span>
            <input
              className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-sm text-zinc-100"
              value={persona}
              onChange={(e) => setPersona(e.target.value)}
              placeholder="ops-lead"
            />
          </label>
        </div>

        <label className="block space-y-1 text-xs text-zinc-400">
          <span>Business task (the prompt the agent receives)</span>
          <textarea
            className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-sm text-zinc-100"
            rows={2}
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            placeholder="Create a high-priority task for the on-call to investigate the prod outage before EOD."
          />
        </label>

        <div className="grid grid-cols-2 gap-3">
          <label className="space-y-1 text-xs text-zinc-400">
            <span>Scorer (validated catalog)</span>
            <select
              className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-sm text-zinc-100"
              value={scorer}
              onChange={(e) => {
                setScorer(e.target.value);
                setKpiValues({});
              }}
            >
              <option value="">— select —</option>
              {catalog.map((c) => (
                <option key={c.scorer} value={c.scorer}>
                  {c.scorer}
                </option>
              ))}
            </select>
          </label>
          <label className="space-y-1 text-xs text-zinc-400">
            <span>Threshold (0–1)</span>
            <input
              className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-sm text-zinc-100"
              value={threshold}
              onChange={(e) => setThreshold(e.target.value)}
              placeholder="0.75"
            />
          </label>
        </div>

        {selectedTemplate && (
          <div className="space-y-3 rounded border border-zinc-800 bg-zinc-900/40 p-3">
            <p className="text-xs text-zinc-400">{selectedTemplate.purpose}</p>
            <div className="grid grid-cols-2 gap-3">
              {Object.entries(selectedTemplate.kpis).map(([field, hint]) => {
                const kind = fieldKind(hint);
                const opt = isOptional(hint);
                return (
                  <label
                    key={field}
                    className="space-y-1 text-xs text-zinc-400"
                  >
                    <span>
                      {field}{" "}
                      <span className="text-zinc-600">
                        ({hint}
                        {opt ? "" : ", required"})
                      </span>
                    </span>
                    {kind === "bool" ? (
                      <input
                        type="checkbox"
                        checked={kpiValues[field] === true}
                        onChange={(e) =>
                          setKpiValues((s) => ({
                            ...s,
                            [field]: e.target.checked,
                          }))
                        }
                      />
                    ) : (
                      <input
                        className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-sm text-zinc-100"
                        value={isStringValue(kpiValues[field]) ? kpiValues[field] : ""}
                        onChange={(e) =>
                          setKpiValues((s) => ({
                            ...s,
                            [field]: e.target.value,
                          }))
                        }
                        placeholder={
                          kind === "list"
                            ? "comma,separated,values"
                            : kind === "int"
                              ? "number"
                              : ""
                        }
                      />
                    )}
                  </label>
                );
              })}
            </div>
          </div>
        )}

        <div className="flex justify-end">
          <Button onClick={addTask} disabled={!canAdd}>
            {busy ? (
              <Loader2 className="h-4 w-4 animate-spin" />
            ) : (
              <Plus className="h-4 w-4" />
            )}
            Add task
          </Button>
        </div>
      </section>
    </div>
  );
}

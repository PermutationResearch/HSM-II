"use client";

import { useQuery } from "@tanstack/react-query";
import { Moon, Sparkles } from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";

function useAttentions(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "intelligence", "attentions", companyId],
    queryFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/intelligence/attentions?limit=20`,
      );
      if (!r.ok) throw new Error(String(r.status));
      return r.json();
    },
    enabled: !!companyId,
  });
}

function useDreams(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "intelligence", "dreams", companyId],
    queryFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/intelligence/dreams?limit=15`,
      );
      if (!r.ok) throw new Error(String(r.status));
      return r.json();
    },
    enabled: !!companyId,
  });
}

export function AttentionsDreamsPanel() {
  const { companyId } = useWorkspace();
  const apiBase = getConsoleApiBase();
  const att = useAttentions(apiBase, companyId);
  const dreams = useDreams(apiBase, companyId);

  // SAFETY: the intelligence attentions endpoint owns the task rows consumed by this panel.
  const tasks = (att.data?.tasks ?? []) as Array<{ id: string; title: string; state: string }>;
  // SAFETY: the intelligence dreams endpoint owns the dream rows consumed by this panel.
  const dreamRows = (dreams.data?.dreams ?? []) as Array<{
    id: string;
    title?: string;
    summary_l0?: string;
    artifact_type?: string;
  }>;

  return (
    <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
      <section className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-4">
        <div className="flex items-center gap-2 mb-3">
          <Sparkles className="w-4 h-4 text-amber-400" />
          <h3 className="text-[13px] font-semibold text-gray-100">Attentions</h3>
        </div>
        <ul className="space-y-2 max-h-48 overflow-y-auto">
          {tasks.length === 0 ? (
            <li className="text-[11px] text-gray-600">Nothing urgent on the graph</li>
          ) : (
            tasks.map((t) => (
              <li key={t.id} className="text-[11px]">
                <span className="text-gray-200">{t.title}</span>
                <span className="text-gray-500 ml-2 font-mono">{t.state}</span>
              </li>
            ))
          )}
        </ul>
      </section>
      <section className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-4">
        <div className="flex items-center gap-2 mb-3">
          <Moon className="w-4 h-4 text-indigo-400" />
          <h3 className="text-[13px] font-semibold text-gray-100">Dreams</h3>
        </div>
        <ul className="space-y-2 max-h-48 overflow-y-auto">
          {dreamRows.length === 0 ? (
            <li className="text-[11px] text-gray-600">No episodic dream entries yet</li>
          ) : (
            dreamRows.map((d) => (
              <li key={d.id} className="text-[11px] text-gray-300">
                <p className="font-medium text-gray-200">{d.title ?? d.artifact_type ?? "Dream"}</p>
                {d.summary_l0 ? (
                  <p className="text-[10px] text-gray-500 line-clamp-2 mt-0.5">{d.summary_l0}</p>
                ) : null}
              </li>
            ))
          )}
        </ul>
      </section>
    </div>
  );
}

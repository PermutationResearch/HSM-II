"use client";

import { FileText, Loader2, RefreshCw } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { WorkspaceDocumentUpload } from "@/app/components/console/WorkspaceDocumentUpload";
import { useMemoryArtifacts } from "@/app/lib/hsm-queries";
import {
  artifactStatusLabel,
  indexedArtifacts,
  type NotebookSource,
} from "@/app/lib/notebook-sources";
import { cn } from "@/app/lib/utils";
import type { HsmMemoryArtifact } from "@/app/lib/hsm-api-types";

const NOTEBOOK_DIR = "notebook/sources";

type Props = {
  apiBase: string;
  companyId: string;
  /** Highlight a source from chat footnotes. */
  highlightedSourceId?: string | null;
  onSelectSource?: (source: NotebookSource | HsmMemoryArtifact) => void;
};

function statusTone(status: HsmMemoryArtifact["extraction_status"]): string {
  if (status === "indexed") return "text-emerald-400/90 bg-emerald-500/10";
  if (status === "failed" || status === "dead_letter") return "text-red-400/90 bg-red-500/10";
  return "text-amber-400/90 bg-amber-500/10";
}

export function DocumentSourcesNotebook({
  apiBase,
  companyId,
  highlightedSourceId,
  onSelectSource,
}: Props) {
  const qc = useQueryClient();
  const { data: artifacts = [], isLoading, refetch, isFetching } = useMemoryArtifacts(
    apiBase,
    companyId,
  );
  const ready = indexedArtifacts(artifacts);
  const pending = artifacts.filter((a) => a.extraction_status !== "indexed");

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="shrink-0 border-b border-[#1a1a1a] px-4 py-3">
        <div className="flex items-start justify-between gap-2">
          <div>
            <h2 className="font-sans text-[13px] font-semibold text-[#e8e8e8]">Notebook sources</h2>
            <p className="mt-0.5 font-sans text-[11px] leading-snug text-[#666666]">
              Upload PDFs and files once — they stay in this company notebook and ground agent chat
              automatically.
            </p>
          </div>
          <button
            type="button"
            title="Refresh sources"
            onClick={() => {
              void refetch();
              void qc.invalidateQueries({ queryKey: ["hsm", "memory-artifacts", apiBase, companyId] });
            }}
            className="flex size-7 shrink-0 items-center justify-center rounded-lg text-[#555555] hover:bg-white/[0.06] hover:text-[#999999]"
          >
            {isFetching ? (
              <Loader2 className="size-3.5 animate-spin" aria-hidden />
            ) : (
              <RefreshCw className="size-3.5" strokeWidth={1.5} aria-hidden />
            )}
          </button>
        </div>
        <div className="mt-2 flex flex-wrap gap-2 font-mono text-[10px] text-[#555555]">
          <span className="rounded-md bg-white/[0.04] px-2 py-0.5">{ready.length} indexed</span>
          {pending.length > 0 ? (
            <span className="rounded-md bg-amber-500/10 px-2 py-0.5 text-amber-400/90">
              {pending.length} processing
            </span>
          ) : null}
        </div>
      </div>

      <div className="shrink-0 border-b border-[#1a1a1a] px-4 py-3">
        <WorkspaceDocumentUpload
          apiBase={apiBase}
          companyId={companyId}
          uploadDir={NOTEBOOK_DIR}
          onUploaded={() => {
            void refetch();
            void qc.invalidateQueries({ queryKey: ["hsm", "memory-artifacts", apiBase, companyId] });
          }}
        />
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-2 py-2">
        {isLoading ? (
          <p className="px-2 py-4 font-sans text-[12px] text-[#666666]">Loading sources…</p>
        ) : artifacts.length === 0 ? (
          <div className="mx-2 rounded-xl border border-dashed border-[#2a2a2a] bg-[#0a0a0c] px-4 py-8 text-center">
            <FileText className="mx-auto mb-2 size-8 text-[#333333]" aria-hidden />
            <p className="font-sans text-[12px] font-medium text-[#aaaaaa]">No sources yet</p>
            <p className="mt-1 font-sans text-[11px] text-[#555555]">
              Drop files above — they appear here when indexing completes.
            </p>
          </div>
        ) : (
          <ul className="space-y-1">
            {artifacts.map((a) => {
              const title = a.title || a.source_uri || a.id;
              const active = highlightedSourceId === a.id || highlightedSourceId === a.memory_id;
              return (
                <li key={a.id}>
                  <button
                    type="button"
                    onClick={() => onSelectSource?.(a)}
                    className={cn(
                      "w-full rounded-lg px-3 py-2.5 text-left transition-colors",
                      active ? "bg-[#8ab4ff]/10 ring-1 ring-[#8ab4ff]/30" : "hover:bg-white/[0.04]",
                    )}
                  >
                    <div className="flex items-start gap-2">
                      <FileText className="mt-0.5 size-3.5 shrink-0 text-[#555555]" aria-hidden />
                      <div className="min-w-0 flex-1">
                        <p className="truncate font-sans text-[12px] font-medium text-[#d0d0d0]">
                          {title}
                        </p>
                        <p className="mt-0.5 truncate font-mono text-[10px] text-[#555555]">
                          {a.media_type}
                          {a.source_uri ? ` · ${a.source_uri}` : ""}
                        </p>
                        <span
                          className={cn(
                            "mt-1.5 inline-block rounded px-1.5 py-0.5 font-mono text-[9px] uppercase tracking-wide",
                            statusTone(a.extraction_status),
                          )}
                        >
                          {artifactStatusLabel(a.extraction_status)}
                        </span>
                      </div>
                    </div>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}

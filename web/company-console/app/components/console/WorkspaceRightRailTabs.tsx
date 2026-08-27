"use client";

import { RefreshCw } from "lucide-react";

import { cn } from "@/app/lib/utils";

export type WorkspaceRightRailTab = "agents" | "files" | "sources";

type WorkspaceRightRailTabsProps = {
  activeTab: WorkspaceRightRailTab;
  sourceCount: number;
  onSelect: (tab: WorkspaceRightRailTab) => void;
  onRefresh: () => void;
};

function tabClass(active: boolean): string {
  return cn(
    "rounded-md px-3 py-1 font-sans text-[12px] font-medium transition-colors",
    active ? "bg-white/[0.1] text-[#e0e0e0]" : "text-[#555555] hover:text-[#999999]",
  );
}

export function WorkspaceRightRailTabs({ activeTab, sourceCount, onSelect, onRefresh }: WorkspaceRightRailTabsProps) {
  return (
    <div className="flex shrink-0 items-center justify-between gap-2 border-b border-[#1a1a1a] px-4 py-2.5">
      <div className="flex rounded-lg bg-[#111113] p-0.5">
        <button type="button" title="Agents and chat" onClick={() => onSelect("agents")} className={tabClass(activeTab === "agents")}>Agents</button>
        <button type="button" title="Notebook document sources" onClick={() => onSelect("sources")} className={tabClass(activeTab === "sources")}>
          Sources
          {sourceCount > 0 ? <span className="ml-1.5 rounded-full bg-[#8ab4ff]/15 px-1.5 py-0.5 font-mono text-[9px] text-[#8ab4ff]">{sourceCount}</span> : null}
        </button>
        <button type="button" title="Workspace files" onClick={() => onSelect("files")} className={tabClass(activeTab === "files")}>Files</button>
      </div>
      <button type="button" title="Refresh" onClick={onRefresh} className="flex size-7 items-center justify-center rounded-lg text-[#444444] transition-colors hover:bg-white/[0.06] hover:text-[#999999]">
        <RefreshCw className="size-3" strokeWidth={1.5} />
      </button>
    </div>
  );
}

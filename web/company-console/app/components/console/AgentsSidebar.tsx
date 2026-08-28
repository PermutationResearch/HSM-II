"use client";

import { useState } from "react";
import { MessageSquare, RefreshCw } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { cn } from "@/app/lib/utils";
import { useCompanyAgents } from "@/app/lib/hsm-queries";
import { AgentChatSheet } from "./AgentChatSheet";
import type { HsmCompanyAgentRow } from "@/app/lib/hsm-api-types";
import type { PropertiesSelection } from "@/app/context/WorkspaceContext";

type Props = {
  apiBase: string;
  companyId: string | null;
  propertiesSelection: PropertiesSelection;
  setPropertiesSelection: (s: PropertiesSelection) => void;
};

function presenceColor(status: string): string {
  switch (status) {
    case "active":
      return "bg-emerald-500";
    case "inactive":
    case "paused":
      return "bg-amber-400";
    case "terminated":
      return "bg-red-500/60";
    default:
      return "bg-muted-foreground/30";
  }
}

function presenceLabel(status: string): string {
  switch (status) {
    case "active":
      return "online";
    case "inactive":
    case "paused":
      return "away";
    case "terminated":
      return "offline";
    default:
      return status;
  }
}

export function AgentsSidebar({ apiBase, companyId, propertiesSelection, setPropertiesSelection }: Props) {
  const { data: agents = [], isLoading, refetch } = useCompanyAgents(apiBase, companyId);
  const [chatAgent, setChatAgent] = useState<HsmCompanyAgentRow | null>(null);
  const [chatOpen, setChatOpen] = useState(false);

  function openChat(agent: HsmCompanyAgentRow) {
    setChatAgent(agent);
    setChatOpen(true);
  }

  const visible = agents.filter((a) => a.status !== "terminated");

  return (
    <>
      <div className="flex h-full flex-col">
        {/* Header */}
        <div className="flex items-center justify-between border-b border-admin-border px-3 py-2">
          <span className="font-mono text-[11px] font-semibold uppercase tracking-wide text-admin-muted">
            Agents
            {!isLoading && visible.length > 0 && (
              <span className="ml-1 text-muted-foreground/60">({visible.length})</span>
            )}
          </span>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            className="text-admin-muted hover:bg-white/5"
            onClick={() => void refetch()}
            title="Refresh agents"
          >
            <RefreshCw className="size-3.5" />
          </Button>
        </div>

        {/* Agents list */}
        <ScrollArea className="min-h-0 flex-1">
          {!companyId ? (
            <p className="px-3 py-4 text-xs text-muted-foreground">Select a company.</p>
          ) : isLoading ? (
            <div className="space-y-1 p-2">
              {Array.from({ length: 5 }).map((_, i) => (
                <Skeleton key={i} className="h-9 w-full rounded" />
              ))}
            </div>
          ) : visible.length === 0 ? (
            <p className="px-3 py-4 text-xs text-muted-foreground">No agents found.</p>
          ) : (
            <div className="space-y-0.5 p-1.5">
              {visible.map((agent) => (
                <div
                  key={agent.id}
                  className={cn(
                    "group flex items-center gap-2 rounded px-2 py-1.5 transition-colors hover:bg-white/5",
                    propertiesSelection?.kind === "agent" && propertiesSelection.id === agent.id
                      ? "bg-primary/10"
                      : "",
                  )}
                >
                  {/* Presence dot */}
                  <span
                    className={cn("size-2 shrink-0 rounded-full", presenceColor(agent.status))}
                    title={presenceLabel(agent.status)}
                  />

                  {/* Name + role */}
                  <button
                    type="button"
                    className="min-w-0 flex-1 text-left"
                    onClick={() =>
                      setPropertiesSelection({ kind: "agent", id: agent.id, name: agent.name })
                    }
                  >
                    <span className="block truncate font-mono text-xs text-foreground">{agent.name}</span>
                    <span className="block truncate text-[10px] text-muted-foreground">{agent.role}</span>
                  </button>

                  {/* Chat button — visible on hover */}
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    className="shrink-0 opacity-0 transition-opacity group-hover:opacity-100"
                    onClick={() => openChat(agent)}
                    title={`Chat with ${agent.name}`}
                  >
                    <MessageSquare className="size-3.5" />
                  </Button>
                </div>
              ))}
            </div>
          )}
        </ScrollArea>

        {/* Properties panel for selected item */}
        {propertiesSelection && (
          <div className="border-t border-admin-border px-3 py-3">
            <p className="mb-1.5 font-mono text-[10px] uppercase tracking-wide text-admin-muted">
              {propertiesSelection.kind === "task" ? "Task" : "Agent"}
            </p>
            <p className="break-all text-xs font-medium text-foreground">
              {propertiesSelection.kind === "task"
                ? (propertiesSelection.title ?? propertiesSelection.id)
                : (propertiesSelection.name ?? propertiesSelection.id)}
            </p>
            <p className="mt-0.5 break-all font-mono text-[10px] text-muted-foreground">
              {propertiesSelection.id}
            </p>
            {propertiesSelection.kind === "agent" && (
              <Button
                type="button"
                variant="outline"
                size="xs"
                className="mt-2 w-full gap-1.5 border-admin-border text-xs"
                onClick={() => {
                  const agent = agents.find((a) => a.id === propertiesSelection.id);
                  if (agent) openChat(agent);
                }}
              >
                <MessageSquare className="size-3.5" />
                Chat
              </Button>
            )}
            <Button
              variant="ghost"
              size="xs"
              className="mt-1 w-full text-xs text-muted-foreground"
              onClick={() => setPropertiesSelection(null)}
            >
              Clear
            </Button>
          </div>
        )}
      </div>

      {/* Chat sheet */}
      {companyId && (
        <AgentChatSheet
          open={chatOpen}
          onOpenChange={setChatOpen}
          agent={chatAgent}
          companyId={companyId}
          apiBase={apiBase}
        />
      )}
    </>
  );
}

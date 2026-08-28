"use client";

import { Suspense, useMemo, useRef, useState } from "react";
import { useParams } from "next/navigation";
import { ArrowLeft, Send } from "lucide-react";
import Link from "next/link";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyAgents, useCompanyTasks, useCreateTask } from "@/app/lib/hsm-queries";
import { cn } from "@/app/lib/utils";

function relativeTime(iso: string): string {
  const ms = Date.now() - new Date(iso).getTime();
  const m = Math.floor(ms / 60000);
  if (m < 1) return "just now";
  if (m < 60) return `${m}m ago`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h ago`;
  return `${Math.floor(h / 24)}d ago`;
}

function AgentThreadContent() {
  const { name } = useParams<{ name: string }>();
  const agentName = decodeURIComponent(name);
  const { apiBase, companyId, companies } = useWorkspace();
  const company = companies.find((c) => c.id === companyId);
  const prefix = (company?.issue_key_prefix ?? "HSM").toUpperCase();

  const { data: agents = [] } = useCompanyAgents(apiBase, companyId);
  const { data: tasks = [], isLoading } = useCompanyTasks(apiBase, companyId);
  const createTask = useCreateTask(apiBase, companyId);

  const agent = agents.find((a) => a.name === agentName);

  // Tasks for this agent (owner or checked out)
  const agentTasks = useMemo(
    () =>
      tasks
        .filter(
          (t) =>
            t.owner_persona === agentName ||
            t.checked_out_by === agentName,
        )
        .sort((a, b) => {
          const ta = a.run?.updated_at ?? a.run?.finished_at ?? "";
          const tb = b.run?.updated_at ?? b.run?.finished_at ?? "";
          return tb.localeCompare(ta);
        }),
    [tasks, agentName],
  );

  // Compose
  const [msg, setMsg] = useState("");
  const [spec, setSpec] = useState("");
  const [showSpec, setShowSpec] = useState(false);
  const [sendErr, setSendErr] = useState<string | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  const send = async () => {
    if (!msg.trim()) return;
    setSendErr(null);
    try {
      await createTask.mutateAsync({
        title: msg.trim(),
        specification: spec.trim() || null,
        owner_persona: agentName,
      });
      setMsg("");
      setSpec("");
      setShowSpec(false);
    } catch (e) {
      setSendErr(e instanceof Error ? e.message : String(e));
    }
  };

  const handleKey = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void send();
    }
  };

  if (!companyId) return <p className="pc-page-desc">Select a company in the header.</p>;

  return (
    <div className="flex h-[calc(100vh-7rem)] flex-col">
      {/* Header */}
      <div className="flex items-center gap-3 border-b border-admin-border pb-4">
        <Link
          href="/workspace/agents"
          className="flex items-center gap-1 font-mono text-[11px] text-admin-muted hover:text-foreground"
        >
          <ArrowLeft className="size-3" />
          Agents
        </Link>
        <span className="text-admin-muted">/</span>
        <div className="flex items-center gap-2">
          <span className="font-mono text-sm font-semibold text-foreground">{agentName}</span>
          {agent ? (
            <>
              <Badge variant="outline" className="font-mono text-[9px] uppercase border-admin-border">
                {agent.status}
              </Badge>
              <span className="font-mono text-[11px] text-admin-muted">{agent.role}</span>
            </>
          ) : null}
        </div>
      </div>

      {/* Thread */}
      <ScrollArea className="flex-1 py-4">
        {isLoading ? (
          <div className="space-y-3">
            {Array.from({ length: 3 }).map((_, i) => (
              <Skeleton key={i} className="h-24 rounded-xl" />
            ))}
          </div>
        ) : agentTasks.length === 0 ? (
          <div className="flex flex-col items-center justify-center py-16 text-center">
            <p className="font-mono text-sm text-admin-muted">No tasks yet.</p>
            <p className="mt-1 text-xs text-muted-foreground">
              Send a message below to assign work to {agentName}.
            </p>
          </div>
        ) : (
          <div className="space-y-3">
            {agentTasks.map((t) => {
              const isLive =
                t.run?.status === "running" ||
                !!t.checked_out_by ||
                /progress/i.test(t.state);
              const failed = t.run?.status === "error";
              const done = t.run?.status === "success";
              const key =
                typeof t.display_number === "number"
                  ? `${prefix}-${t.display_number}`
                  : `HSM-${t.id.slice(0, 8)}`;
              const ts = t.run?.updated_at ?? t.run?.finished_at ?? "";

              return (
                <div
                  key={t.id}
                  className="rounded-xl border border-admin-border bg-card p-4"
                >
                  <div className="flex items-start justify-between gap-3">
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-mono text-[10px] text-admin-muted">{key}</span>
                        {isLive ? (
                          <span className="flex items-center gap-1 rounded bg-[#4A9E5C]/15 px-1.5 py-0.5 font-mono text-[9px] font-semibold text-[#7EE787]">
                            <span className="h-1.5 w-1.5 rounded-full bg-[#7EE787]" />
                            LIVE
                          </span>
                        ) : failed ? (
                          <span className="rounded bg-[#D71921]/12 px-1.5 py-0.5 font-mono text-[9px] font-semibold text-[#FF7B72]">
                            FAILED
                          </span>
                        ) : done ? (
                          <span className="rounded bg-[#388BFD]/10 px-1.5 py-0.5 font-mono text-[9px] font-semibold text-[#79C0FF]">
                            DONE
                          </span>
                        ) : (
                          <Badge variant="secondary" className="font-mono text-[9px]">
                            {t.state}
                          </Badge>
                        )}
                        {ts ? (
                          <span className="font-mono text-[9px] text-admin-muted">{relativeTime(ts)}</span>
                        ) : null}
                      </div>
                      <p className="mt-1 font-medium text-foreground">{t.title}</p>
                      {t.specification ? (
                        <p className="mt-1 line-clamp-2 text-xs text-muted-foreground">{t.specification}</p>
                      ) : null}
                    </div>
                    {typeof t.run?.tool_calls === "number" && t.run.tool_calls > 0 ? (
                      <span className="shrink-0 font-mono text-[10px] text-admin-muted">
                        {t.run.tool_calls} calls
                      </span>
                    ) : null}
                  </div>
                  {t.run?.log_tail ? (
                    <div className="mt-3 overflow-hidden rounded-lg border border-[#333333] bg-black">
                      <div className="flex items-center gap-1.5 border-b border-[#222222] px-2 py-1">
                        <span className="h-1.5 w-1.5 rounded-full bg-[#D71921]" />
                        <span className="h-1.5 w-1.5 rounded-full bg-[#D4A843]" />
                        <span className="h-1.5 w-1.5 rounded-full bg-[#4A9E5C]" />
                        <span className="flex-1" />
                        <span className="font-mono text-[9px] uppercase tracking-wide text-[#666666]">log</span>
                      </div>
                      <pre className="max-h-[120px] overflow-auto p-2 font-mono text-[9px] leading-relaxed text-[#999999] whitespace-pre-wrap break-words">
                        {t.run.log_tail.length > 3000 ? t.run.log_tail.slice(-3000) : t.run.log_tail}
                      </pre>
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>
        )}
      </ScrollArea>

      {/* Compose */}
      <div className="border-t border-admin-border pt-4">
        {sendErr ? <p className="mb-2 text-xs text-destructive">{sendErr}</p> : null}
        <div className="rounded-xl border border-admin-border bg-card p-3">
          <textarea
            ref={textareaRef}
            rows={2}
            className="w-full resize-none bg-transparent font-mono text-sm text-foreground placeholder-admin-muted focus:outline-none"
            placeholder={`Message ${agentName}… (⌘↵ to send)`}
            value={msg}
            onChange={(e) => setMsg(e.target.value)}
            onKeyDown={handleKey}
          />
          {showSpec && (
            <textarea
              rows={4}
              className="mt-2 w-full resize-none rounded border border-admin-border bg-black/20 p-2 font-mono text-[11px] text-foreground placeholder-admin-muted focus:outline-none"
              placeholder="Full specification, context, links…"
              value={spec}
              onChange={(e) => setSpec(e.target.value)}
            />
          )}
          <div className="mt-2 flex items-center justify-between">
            <button
              type="button"
              onClick={() => setShowSpec((s) => !s)}
              className={cn(
                "font-mono text-[10px] uppercase tracking-wide transition-colors",
                showSpec ? "text-primary" : "text-admin-muted hover:text-foreground",
              )}
            >
              {showSpec ? "− Spec" : "+ Spec"}
            </button>
            <Button
              size="sm"
              onClick={() => void send()}
              disabled={!msg.trim() || createTask.isPending}
              className="gap-1.5"
            >
              <Send className="size-3" />
              {createTask.isPending ? "Sending…" : "Send"}
            </Button>
          </div>
        </div>
        <p className="mt-1.5 text-center font-mono text-[10px] text-admin-muted">
          Tasks created here are assigned to {agentName} via <code>owner_persona</code>.
        </p>
      </div>
    </div>
  );
}

export default function AgentThreadPage() {
  return (
    <Suspense
      fallback={
        <div className="space-y-3">
          <Skeleton className="h-8 w-48" />
          <Skeleton className="h-64 w-full rounded-xl" />
        </div>
      }
    >
      <AgentThreadContent />
    </Suspense>
  );
}

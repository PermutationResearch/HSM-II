"use client";

import { useEffect, useRef, useState } from "react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import type { HsmCompanyAgentRow, HsmTaskRow } from "@/app/lib/hsm-api-types";
import { useCompanyTasks, useCreateTask, useDeleteAgent, useUpdateAgent } from "@/app/lib/hsm-queries";
import { cn } from "@/app/lib/utils";

type Tab = "chat" | "detail" | "edit";

const STATE_BADGE: Record<string, string> = {
  open: "border-admin-border text-muted-foreground",
  in_progress: "border-warn/50 text-warn",
  done: "border-[#4A9E5C]/40 text-[#7EE787]",
  closed: "border-[#4A9E5C]/40 text-[#7EE787]",
  failed: "border-destructive/40 text-destructive",
  blocked: "border-destructive/40 text-destructive",
};

function relTime(iso: string): string {
  const d = Date.parse(iso);
  if (!d) return "";
  const s = Math.floor((Date.now() - d) / 1000);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}

function ThreadMessage({ task }: { task: HsmTaskRow }) {
  const state = task.state ?? "open";
  const badgeCls = STATE_BADGE[state] ?? "border-admin-border text-muted-foreground";
  const isActive = /progress|doing|active|checkout/i.test(state) || !!task.checked_out_by;

  return (
    <div className="group flex gap-2 py-2 border-b border-admin-border/40 last:border-0">
      {/* indicator dot */}
      <div className="mt-1 shrink-0">
        <span
          className={cn(
            "block size-2 rounded-full",
            isActive ? "animate-pulse bg-warn" : "bg-admin-border",
          )}
        />
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex items-start justify-between gap-1">
          <p className="break-words text-[11px] text-foreground leading-snug">{task.title}</p>
          <Badge
            variant="outline"
            className={cn("shrink-0 font-mono text-[8px] uppercase ml-1", badgeCls)}
          >
            {state}
          </Badge>
        </div>
        {task.run?.log_tail ? (
          <pre className="mt-1 max-h-20 overflow-auto whitespace-pre-wrap break-words rounded bg-black/30 px-2 py-1 font-mono text-[9px] text-muted-foreground leading-relaxed">
            {task.run.log_tail.slice(-600)}
          </pre>
        ) : task.specification ? (
          <p className="mt-0.5 font-mono text-[9px] text-admin-muted line-clamp-2">
            {task.specification}
          </p>
        ) : null}
        <div className="mt-1 flex items-center gap-2">
          {task.checked_out_by && (
            <span className="font-mono text-[9px] text-warn">⚡ {task.checked_out_by}</span>
          )}
          {task.run?.tool_calls != null && task.run.tool_calls > 0 && (
            <span className="font-mono text-[9px] text-muted-foreground">
              {task.run.tool_calls} tool calls
            </span>
          )}
          <span className="ml-auto font-mono text-[9px] text-admin-muted">
            {relTime(task.created_at ?? "")}
          </span>
        </div>
      </div>
    </div>
  );
}

function ChatTab({ agent }: { agent: HsmCompanyAgentRow }) {
  const { apiBase, companyId } = useWorkspace();
  const { data: allTasks = [] } = useCompanyTasks(apiBase, companyId);
  const createTask = useCreateTask(apiBase, companyId);

  const [msg, setMsg] = useState("");
  const [showSpec, setShowSpec] = useState(false);
  const [spec, setSpec] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const bottomRef = useRef<HTMLDivElement>(null);

  const agentTasks = allTasks
    .filter((t) => t.owner_persona === agent.name || t.checked_out_by === agent.name)
    .sort((a, b) => Date.parse(a.created_at ?? "0") - Date.parse(b.created_at ?? "0"));

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [agentTasks.length]);

  const send = async () => {
    if (!msg.trim()) return;
    setErr(null);
    try {
      await createTask.mutateAsync({
        title: msg.trim(),
        specification: spec.trim() || null,
        owner_persona: agent.name,
      } as Parameters<typeof createTask.mutateAsync>[0]);
      setMsg("");
      setSpec("");
      setShowSpec(false);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void send();
    }
  };

  return (
    <div className="flex flex-col flex-1 min-h-0 overflow-hidden">
      {/* Thread */}
      <ScrollArea className="flex-1 min-h-0">
        <div className="px-3 pt-2 pb-1">
          {agentTasks.length === 0 ? (
            <p className="py-8 text-center font-mono text-[10px] text-admin-muted">
              No tasks with {agent.name} yet.
              <br />Send a message below to get started.
            </p>
          ) : (
            agentTasks.map((t) => <ThreadMessage key={t.id} task={t} />)
          )}
          <div ref={bottomRef} />
        </div>
      </ScrollArea>

      {/* Compose — always visible at bottom */}
      <div className="border-t border-admin-border p-2 space-y-1.5 shrink-0">
        {showSpec && (
          <textarea
            rows={3}
            className="w-full rounded border border-admin-border bg-black/30 px-2 py-1.5 font-mono text-[10px] text-foreground placeholder:text-admin-muted focus:outline-none focus:ring-1 focus:ring-primary resize-none"
            placeholder="Full spec / context (optional)…"
            value={spec}
            onChange={(e) => setSpec(e.target.value)}
          />
        )}
        <div className="flex gap-1.5 items-end">
          <textarea
            rows={2}
            className="flex-1 rounded border border-admin-border bg-black/30 px-2 py-1.5 font-mono text-[10px] text-foreground placeholder:text-admin-muted focus:outline-none focus:ring-1 focus:ring-primary resize-none"
            placeholder={`Message ${agent.name}… (⌘↵ send)`}
            value={msg}
            onChange={(e) => setMsg(e.target.value)}
            onKeyDown={onKeyDown}
          />
          <div className="flex flex-col gap-1">
            <button
              type="button"
              title="Attach spec"
              onClick={() => setShowSpec((v) => !v)}
              className={cn(
                "rounded px-1.5 py-0.5 font-mono text-[9px] transition-colors border",
                showSpec
                  ? "border-primary/40 text-primary"
                  : "border-admin-border text-admin-muted hover:text-foreground",
              )}
            >
              spec
            </button>
            <Button
              size="xs"
              onClick={() => void send()}
              disabled={createTask.isPending || !msg.trim()}
              className="text-[10px]"
            >
              {createTask.isPending ? "…" : "Send"}
            </Button>
          </div>
        </div>
        {err && <p className="font-mono text-[9px] text-destructive">{err}</p>}
      </div>
    </div>
  );
}

export function AgentDetailPanel({
  agent,
  onClear,
}: {
  agent: HsmCompanyAgentRow;
  onClear: () => void;
}) {
  const { apiBase, companyId } = useWorkspace();
  const updateAgent = useUpdateAgent(apiBase, companyId);
  const deleteAgent = useDeleteAgent(apiBase, companyId);

  const [tab, setTab] = useState<Tab>("chat");

  // Edit state
  const [editRole, setEditRole] = useState(agent.role);
  const [editTitle, setEditTitle] = useState(agent.title ?? "");
  const [editBriefing, setEditBriefing] = useState(agent.briefing ?? "");
  const [editCapabilities, setEditCapabilities] = useState(agent.capabilities ?? "");
  const [editBudget, setEditBudget] = useState(
    agent.budget_monthly_cents != null ? String(agent.budget_monthly_cents / 100) : "",
  );
  const [editErr, setEditErr] = useState<string | null>(null);

  const saveEdit = async () => {
    setEditErr(null);
    try {
      await updateAgent.mutateAsync({
        agentId: agent.id,
        patch: {
          role: editRole || undefined,
          title: editTitle || null,
          briefing: editBriefing || null,
          capabilities: editCapabilities || null,
          budget_monthly_cents: editBudget ? Math.round(parseFloat(editBudget) * 100) : null,
        },
      });
      setTab("detail");
    } catch (e) {
      setEditErr(e instanceof Error ? e.message : String(e));
    }
  };

  const handleDelete = async () => {
    if (!confirm(`Remove agent "${agent.name}" from the roster?`)) return;
    try {
      await deleteAgent.mutateAsync(agent.id);
      onClear();
    } catch (e) {
      setEditErr(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <div className="flex flex-1 flex-col min-h-0">
      {/* Header */}
      <div className="border-b border-admin-border px-3 py-2 shrink-0">
        <div className="flex items-center justify-between gap-2">
          <p className="truncate font-mono text-[11px] font-semibold uppercase tracking-wide text-foreground">
            {agent.name}
          </p>
          <Badge variant="outline" className="shrink-0 border-admin-border font-mono text-[9px] uppercase">
            {agent.status}
          </Badge>
        </div>
        <p className="mt-0.5 truncate font-mono text-[10px] text-admin-muted">{agent.role}</p>
      </div>

      {/* Tabs */}
      <div className="flex gap-0 border-b border-admin-border shrink-0">
        {(["chat", "detail", "edit"] as Tab[]).map((t) => (
          <button
            key={t}
            type="button"
            onClick={() => setTab(t)}
            className={cn(
              "px-3 py-1.5 font-mono text-[10px] uppercase tracking-wide transition-colors",
              tab === t
                ? "border-b-2 border-primary text-primary"
                : "text-admin-muted hover:text-foreground",
            )}
          >
            {t}
          </button>
        ))}
      </div>

      {/* Body — chat has its own scroll/compose layout */}
      <div className="flex-1 min-h-0 overflow-hidden flex flex-col">
        {tab === "chat" && <ChatTab agent={agent} />}

        {tab === "detail" && (
          <ScrollArea className="flex-1">
            <div className="space-y-3 p-3">
              <Row label="Role" value={agent.role} />
              {agent.title ? <Row label="Title" value={agent.title} /> : null}
              {agent.reports_to ? <Row label="Reports to" value={agent.reports_to} /> : null}
              {agent.budget_monthly_cents != null ? (
                <Row label="Budget/mo" value={`$${(agent.budget_monthly_cents / 100).toFixed(2)}`} />
              ) : null}
              {agent.briefing ? (
                <div>
                  <p className="mb-1 font-mono text-[9px] uppercase tracking-wide text-admin-muted">Briefing</p>
                  <pre className="max-h-48 overflow-auto whitespace-pre-wrap break-words rounded border border-admin-border bg-black/20 p-2 font-mono text-[10px] leading-relaxed text-foreground">
                    {agent.briefing}
                  </pre>
                </div>
              ) : null}
              {agent.capabilities ? (
                <div>
                  <p className="mb-1 font-mono text-[9px] uppercase tracking-wide text-admin-muted">Capabilities</p>
                  <pre className="max-h-32 overflow-auto whitespace-pre-wrap break-words rounded border border-admin-border bg-black/20 p-2 font-mono text-[10px] leading-relaxed text-foreground">
                    {agent.capabilities}
                  </pre>
                </div>
              ) : null}
              <p className="break-all font-mono text-[9px] text-admin-muted">{agent.id}</p>
            </div>
          </ScrollArea>
        )}

        {tab === "edit" && (
          <ScrollArea className="flex-1">
            <div className="space-y-2.5 p-3">
              <Field label="Role">
                <input
                  className="w-full rounded border border-admin-border bg-black/30 px-2 py-1.5 font-mono text-xs text-foreground focus:outline-none focus:ring-1 focus:ring-primary"
                  value={editRole}
                  onChange={(e) => setEditRole(e.target.value)}
                />
              </Field>
              <Field label="Title">
                <input
                  className="w-full rounded border border-admin-border bg-black/30 px-2 py-1.5 font-mono text-xs text-foreground focus:outline-none focus:ring-1 focus:ring-primary"
                  value={editTitle}
                  onChange={(e) => setEditTitle(e.target.value)}
                  placeholder="optional"
                />
              </Field>
              <Field label="Budget $/mo">
                <input
                  type="number"
                  min="0"
                  step="0.01"
                  className="w-full rounded border border-admin-border bg-black/30 px-2 py-1.5 font-mono text-xs text-foreground focus:outline-none focus:ring-1 focus:ring-primary"
                  value={editBudget}
                  onChange={(e) => setEditBudget(e.target.value)}
                  placeholder="0.00"
                />
              </Field>
              <Field label="Briefing">
                <textarea
                  rows={5}
                  className="w-full rounded border border-admin-border bg-black/30 px-2 py-1.5 font-mono text-[10px] text-foreground focus:outline-none focus:ring-1 focus:ring-primary"
                  value={editBriefing}
                  onChange={(e) => setEditBriefing(e.target.value)}
                  placeholder="Agent instructions / AGENTS.md content…"
                />
              </Field>
              <Field label="Capabilities">
                <textarea
                  rows={3}
                  className="w-full rounded border border-admin-border bg-black/30 px-2 py-1.5 font-mono text-[10px] text-foreground focus:outline-none focus:ring-1 focus:ring-primary"
                  value={editCapabilities}
                  onChange={(e) => setEditCapabilities(e.target.value)}
                  placeholder="comma-separated or free text"
                />
              </Field>
              {editErr ? <p className="text-xs text-destructive">{editErr}</p> : null}
              <div className="flex gap-2">
                <Button size="xs" onClick={() => void saveEdit()} disabled={updateAgent.isPending}>
                  {updateAgent.isPending ? "Saving…" : "Save"}
                </Button>
                <Button
                  size="xs"
                  variant="ghost"
                  className="text-destructive hover:text-destructive"
                  onClick={() => void handleDelete()}
                  disabled={deleteAgent.isPending}
                >
                  Remove
                </Button>
              </div>
            </div>
          </ScrollArea>
        )}
      </div>

      {/* Footer */}
      <div className="border-t border-admin-border p-2 shrink-0">
        <Button variant="outline" size="xs" className="w-full" onClick={onClear}>
          Close
        </Button>
      </div>
    </div>
  );
}

function Row({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-baseline gap-2">
      <span className="w-20 shrink-0 font-mono text-[9px] uppercase tracking-wide text-admin-muted">{label}</span>
      <span className="min-w-0 break-all font-mono text-[11px] text-foreground">{value}</span>
    </div>
  );
}

function Field({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="space-y-1">
      <p className="font-mono text-[9px] uppercase tracking-wide text-admin-muted">{label}</p>
      {children}
    </div>
  );
}

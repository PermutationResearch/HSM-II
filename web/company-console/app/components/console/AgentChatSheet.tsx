"use client";

import { useEffect, useRef, useState } from "react";
import { Send, Bot } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Textarea } from "@/app/components/ui/textarea";
import {
  Sheet,
  SheetContent,
  SheetHeader,
  SheetTitle,
  SheetDescription,
} from "@/app/components/ui/sheet";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Badge } from "@/app/components/ui/badge";
import { cn } from "@/app/lib/utils";
import type { HsmCompanyAgentRow } from "@/app/lib/hsm-api-types";

type Message = {
  id: string;
  role: "user" | "agent";
  text: string;
  ts: number;
};

function storageKey(companyId: string, agentId: string) {
  return `agent-chat:${companyId}:${agentId}`;
}

function loadMessages(companyId: string, agentId: string): Message[] {
  try {
    const raw = localStorage.getItem(storageKey(companyId, agentId));
    if (!raw) return [];
    return JSON.parse(raw) as Message[];
  } catch {
    return [];
  }
}

function saveMessages(companyId: string, agentId: string, msgs: Message[]) {
  try {
    localStorage.setItem(storageKey(companyId, agentId), JSON.stringify(msgs.slice(-100)));
  } catch {
    // storage full — ignore
  }
}

type Props = {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  agent: HsmCompanyAgentRow | null;
  companyId: string;
  apiBase: string;
};

export function AgentChatSheet({ open, onOpenChange, agent, companyId, apiBase }: Props) {
  const [messages, setMessages] = useState<Message[]>([]);
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const bottomRef = useRef<HTMLDivElement>(null);

  // Load chat history from localStorage when agent changes
  useEffect(() => {
    if (!agent) return;
    setMessages(loadMessages(companyId, agent.id));
    setDraft("");
  }, [companyId, agent?.id]);

  // Auto-scroll to latest message
  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages]);

  async function send() {
    if (!agent || !draft.trim()) return;
    const text = draft.trim();
    setDraft("");
    setSending(true);

    const userMsg: Message = { id: crypto.randomUUID(), role: "user", text, ts: Date.now() };
    const next = [...messages, userMsg];
    setMessages(next);
    saveMessages(companyId, agent.id, next);

    try {
      // Create a task for the agent with the message as its specification.
      // This is the real integration: direct messages become tasks owned by the agent.
      const res = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          title: text.slice(0, 120),
          specification: text,
          owner_persona: agent.name,
          state: "open",
          priority: 1,
        }),
      });

      let agentReply: string;
      if (res.ok) {
        const j = (await res.json().catch(() => ({}))) as { task?: { id?: string } };
        const taskId = j.task?.id ?? "unknown";
        agentReply = `Task created (${taskId.slice(0, 8)}). I'll pick it up shortly.`;
      } else {
        agentReply = "Message received — task creation failed, I'll note it manually.";
      }

      const agentMsg: Message = {
        id: crypto.randomUUID(),
        role: "agent",
        text: agentReply,
        ts: Date.now(),
      };
      const withReply = [...next, agentMsg];
      setMessages(withReply);
      saveMessages(companyId, agent.id, withReply);
    } catch {
      const agentMsg: Message = {
        id: crypto.randomUUID(),
        role: "agent",
        text: "Could not reach the API. Message saved locally.",
        ts: Date.now(),
      };
      const withReply = [...next, agentMsg];
      setMessages(withReply);
      saveMessages(companyId, agent.id, withReply);
    } finally {
      setSending(false);
    }
  }

  function handleKeyDown(e: React.KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void send();
    }
  }

  const isOnline = agent?.status === "active";

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent
        side="right"
        className="flex w-full flex-col gap-0 border-l border-admin-border bg-admin-panel p-0 sm:max-w-md"
      >
        <SheetHeader className="border-b border-admin-border px-4 py-3">
          <div className="flex items-center gap-2">
            <span
              className={cn(
                "size-2 shrink-0 rounded-full",
                isOnline ? "bg-emerald-500" : "bg-muted-foreground/40",
              )}
            />
            <Bot className="size-4 shrink-0 text-primary" strokeWidth={1.5} />
            <SheetTitle className="text-sm font-semibold text-foreground">
              {agent?.name ?? "Agent"}
            </SheetTitle>
            <Badge variant="outline" className="ml-auto font-mono text-[10px] uppercase">
              {agent?.role ?? ""}
            </Badge>
          </div>
          <SheetDescription className="text-xs text-muted-foreground">
            {agent?.title ?? "Direct message"} — messages become tasks assigned to this agent
          </SheetDescription>
        </SheetHeader>

        <ScrollArea className="min-h-0 flex-1 px-4 py-3">
          {messages.length === 0 ? (
            <p className="text-center text-xs text-muted-foreground">
              No messages yet. Send one to create a task for {agent?.name}.
            </p>
          ) : (
            <div className="space-y-3">
              {messages.map((m) => (
                <div
                  key={m.id}
                  className={cn("flex flex-col gap-0.5", m.role === "user" ? "items-end" : "items-start")}
                >
                  <div
                    className={cn(
                      "max-w-[85%] rounded-lg px-3 py-2 text-sm",
                      m.role === "user"
                        ? "bg-primary/20 text-foreground"
                        : "bg-muted text-muted-foreground",
                    )}
                  >
                    {m.text}
                  </div>
                  <span className="px-1 font-mono text-[10px] text-muted-foreground/60">
                    {new Date(m.ts).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
                  </span>
                </div>
              ))}
              <div ref={bottomRef} />
            </div>
          )}
        </ScrollArea>

        <div className="border-t border-admin-border p-3">
          <div className="flex items-end gap-2">
            <Textarea
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={handleKeyDown}
              placeholder={`Message ${agent?.name ?? "agent"}… (⌘↵ to send)`}
              className="min-h-[60px] resize-none border-admin-border bg-admin-bg text-sm"
              disabled={sending}
            />
            <Button
              type="button"
              size="icon-sm"
              onClick={() => void send()}
              disabled={sending || !draft.trim()}
              className="shrink-0"
            >
              <Send className="size-3.5" />
            </Button>
          </div>
        </div>
      </SheetContent>
    </Sheet>
  );
}

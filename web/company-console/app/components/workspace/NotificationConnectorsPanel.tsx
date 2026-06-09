"use client";

import { useState } from "react";
import { BellRing, MessageSquare, Send } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";

type Channel = { id: string; provider: "slack" | "discord"; target: string; events: string[] };

export function NotificationConnectorsPanel() {
  const [provider, setProvider] = useState<"slack" | "discord">("slack");
  const [target, setTarget] = useState("#company-os");
  const [event, setEvent] = useState("approval_required");
  const [channels, setChannels] = useState<Channel[]>([]);

  function addChannel() {
    setChannels((prev) => [{ id: crypto.randomUUID(), provider, target, events: [event] }, ...prev]);
  }

  return (
    <div className="space-y-6">
      <div className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Connectors</p>
        <h1 className="pc-page-title">Notifications</h1>
        <p className="pc-page-desc">
          Productized Slack and Discord notification wiring for approvals, routine runs, failed workers, and releases.
        </p>
      </div>

      <section className="rounded-xl border border-admin-border bg-card p-4">
        <div className="grid gap-3 md:grid-cols-[160px_1fr_220px_auto]">
          <div className="space-y-2">
            <Label>Provider</Label>
            <Select value={provider} onValueChange={(v) => setProvider(v === "discord" ? "discord" : "slack")}>
              <SelectTrigger><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem value="slack">Slack</SelectItem>
                <SelectItem value="discord">Discord</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <div className="space-y-2">
            <Label>Channel or webhook</Label>
            <Input value={target} onChange={(e) => setTarget(e.target.value)} />
          </div>
          <div className="space-y-2">
            <Label>Event</Label>
            <Select value={event} onValueChange={setEvent}>
              <SelectTrigger><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem value="approval_required">Approval required</SelectItem>
                <SelectItem value="routine_completed">Routine completed</SelectItem>
                <SelectItem value="worker_failed">Worker failed</SelectItem>
                <SelectItem value="release_ready">Release ready</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <Button onClick={addChannel} className="mt-auto gap-2">
            <BellRing className="size-4" />
            Add
          </Button>
        </div>
      </section>

      <div className="grid gap-3">
        {channels.length === 0 ? <p className="text-sm text-muted-foreground">No notification channels configured yet.</p> : null}
        {channels.map((channel) => (
          <div key={channel.id} className="rounded-xl border border-admin-border bg-card p-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-3">
                {channel.provider === "slack" ? <MessageSquare className="size-4 text-primary" /> : <Send className="size-4 text-primary" />}
                <div>
                  <p className="text-sm font-medium">{channel.target}</p>
                  <p className="text-xs text-muted-foreground">{channel.provider}</p>
                </div>
              </div>
              <div className="flex flex-wrap gap-2">
                {channel.events.map((item) => <Badge key={item} variant="outline">{item.replace("_", " ")}</Badge>)}
              </div>
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

"use client";

import { useState } from "react";
import { BellRing, MessageSquare, Send } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCreateTriggerSubscriptionMutation, useTriggerSubscriptions } from "@/app/lib/hsm-queries";
import { buildNotificationSubscriptionPayload } from "@/app/lib/durable-workspace-surfaces";
import { isStringValue } from "@/app/lib/json-value";

export function NotificationConnectorsPanel() {
  const { apiBase, companyId } = useWorkspace();
  const [provider, setProvider] = useState<"slack" | "discord">("slack");
  const [target, setTarget] = useState("#company-os");
  const [event, setEvent] = useState("approval_required");
  const subscriptions = useTriggerSubscriptions(apiBase, companyId);
  const createSubscription = useCreateTriggerSubscriptionMutation(apiBase, companyId ?? "");
  const channels = (subscriptions.data ?? []).filter(
    (subscription) =>
      subscription.action_type === "send_notification" &&
      (subscription.provider_key === "slack" || subscription.provider_key === "discord"),
  );

  function addChannel() {
    if (!companyId || !target.trim()) return;
    createSubscription.mutate(buildNotificationSubscriptionPayload({ provider, target, event }));
  }

  const error = subscriptions.error ?? createSubscription.error;

  return (
    <div className="space-y-6">
      <div className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Connectors</p>
        <h1 className="pc-page-title">Notifications</h1>
        <p className="pc-page-desc">
          Save durable Slack and Discord notification drafts. Delivery is not activated because send_notification has no runtime executor yet.
        </p>
      </div>

      {!companyId ? <p className="text-sm text-muted-foreground">Select a company to configure notification channels.</p> : null}
      <section className="rounded-xl border border-admin-border bg-card p-4">
        <div className="grid gap-3 md:grid-cols-[160px_1fr_220px_auto]">
          <div className="space-y-2">
            <Label>Provider</Label>
            <Select value={provider} onValueChange={(value) => setProvider(value === "discord" ? "discord" : "slack")}>
              <SelectTrigger><SelectValue /></SelectTrigger>
              <SelectContent><SelectItem value="slack">Slack</SelectItem><SelectItem value="discord">Discord</SelectItem></SelectContent>
            </Select>
          </div>
          <div className="space-y-2"><Label>Channel or target reference</Label><Input value={target} onChange={(e) => setTarget(e.target.value)} /><p className="text-[11px] text-muted-foreground">Keep webhook credentials in the connector vault.</p></div>
          <div className="space-y-2">
            <Label>Event</Label>
            <Select value={event} onValueChange={setEvent}>
              <SelectTrigger><SelectValue /></SelectTrigger>
              <SelectContent><SelectItem value="approval_required">Approval required</SelectItem><SelectItem value="routine_completed">Routine completed</SelectItem><SelectItem value="worker_failed">Worker failed</SelectItem><SelectItem value="release_ready">Release ready</SelectItem></SelectContent>
            </Select>
          </div>
          <Button onClick={addChannel} disabled={!companyId || !target.trim() || createSubscription.isPending} className="mt-auto gap-2">
            <BellRing className="size-4" />
            {createSubscription.isPending ? "Saving…" : "Save draft"}
          </Button>
        </div>
        <p className="mt-3 text-xs text-amber-300">Delivery is not activated. A configured connector account is required, and the server stores this draft disabled.</p>
        {error ? <p role="alert" className="mt-3 text-sm text-red-400">{error instanceof Error ? error.message : String(error)}</p> : null}
      </section>

      <div className="grid gap-3">
        {subscriptions.isLoading ? <p className="text-sm text-muted-foreground">Loading notification subscriptions…</p> : null}
        {!subscriptions.isLoading && channels.length === 0 ? <p className="text-sm text-muted-foreground">No durable notification drafts configured yet.</p> : null}
        {channels.map((channel) => {
          const channelProvider = channel.provider_key === "discord" ? "discord" : "slack";
          const storedTarget = isStringValue(channel.action_payload?.target) ? channel.action_payload.target : "Target stored in connector config";
          return (
            <div key={channel.id} className="rounded-xl border border-admin-border bg-card p-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex items-center gap-3">
                  {channelProvider === "slack" ? <MessageSquare className="size-4 text-primary" /> : <Send className="size-4 text-primary" />}
                  <div><p className="text-sm font-medium">{storedTarget}</p><p className="text-xs text-muted-foreground">{channelProvider} · Draft · Delivery is not activated</p></div>
                </div>
                <Badge variant="outline">{channel.event_type.replaceAll("_", " ")}</Badge>
              </div>
              {channel.last_error ? <p className="mt-2 text-xs text-red-400">{channel.last_error}</p> : null}
            </div>
          );
        })}
      </div>
    </div>
  );
}

"use client";

import { useRef, useState } from "react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { companyOsUrl } from "@/app/lib/company-api-url";
import type { RunStoryLegalAction } from "@/app/lib/run-story";
import type { JsonObject } from "@/app/lib/json-value";

export function RunStoryActionBar({
  apiBase,
  actions,
  onChanged,
}: {
  apiBase: string;
  actions: RunStoryLegalAction[];
  onChanged: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [capabilityHash, setCapabilityHash] = useState("");
  const statusRef = useRef<HTMLParagraphElement>(null);

  async function mutate(action: RunStoryLegalAction, body: JsonObject) {
    if (!action.endpoint || !action.method) return;
    setBusy(true);
    setMessage("");
    try {
      const response = await fetch(companyOsUrl(apiBase, action.endpoint), {
        method: action.method,
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      // SAFETY: every legal run-action endpoint shares the documented optional string error envelope.
      const result = (await response.json().catch(() => ({}))) as { error?: string };
      if (!response.ok) throw new Error(result.error ?? response.statusText);
      setMessage(`${action.label} recorded.`);
      onChanged();
    } catch (error) {
      setMessage(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
      requestAnimationFrame(() => statusRef.current?.focus());
    }
  }

  const approval = actions.find((action) => action.id === "decide_approval");
  const cancel = actions.find((action) => action.id === "cancel");
  const rewind = actions.find((action) => action.id === "rewind");

  return (
    <div className="sticky bottom-2 z-10 space-y-2 rounded border border-admin-border bg-background/95 p-2 shadow-lg backdrop-blur-sm motion-reduce:backdrop-blur-none" aria-label="Legal run actions">
      <div className="flex flex-wrap items-center gap-2">
        {approval ? (
          <>
            <Button size="sm" disabled={busy} onClick={() => void mutate(approval, { decision: "approved" })}>Approve</Button>
            <Button size="sm" variant="outline" disabled={busy} onClick={() => void mutate(approval, { decision: "rejected" })}>Reject</Button>
          </>
        ) : null}
        {cancel ? <Button size="sm" variant="destructive" disabled={busy} onClick={() => void mutate(cancel, { status: "cancelled", finished_at: true })}>Cancel run</Button> : null}
        {rewind ? (
          <>
            <Input aria-label="Rewind capability hash" value={capabilityHash} onChange={(event) => setCapabilityHash(event.target.value)} placeholder="Rewind capability" className="h-8 max-w-64 font-mono text-xs" />
            <Button size="sm" variant="outline" disabled={busy || !capabilityHash.trim()} onClick={() => void mutate(rewind, { capability_hash: capabilityHash.trim() })}>Restore point</Button>
          </>
        ) : null}
        {!approval && !cancel && !rewind ? <span className="px-1 text-xs text-muted-foreground">No mutation is currently offered by the server.</span> : null}
      </div>
      <p ref={statusRef} tabIndex={-1} role="status" aria-live="polite" aria-atomic="true" className="min-h-4 font-mono text-[10px] text-muted-foreground focus:outline-none">
        {busy ? "Recording governed action…" : message}
      </p>
    </div>
  );
}

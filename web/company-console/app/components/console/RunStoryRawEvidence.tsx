"use client";

import { useState } from "react";
import type { RunStory } from "@/app/lib/run-story";

export function RunStoryRawEvidence({ story }: { story: RunStory }) {
  const [open, setOpen] = useState(false);
  return (
    <details
      className="rounded border border-admin-border/70 bg-black/10"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary className="cursor-pointer px-3 py-2 font-mono text-[10px] text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2">
        Raw ledger evidence · {story.events.length} events
      </summary>
      {open ? (
        <pre className="max-h-[36rem] overflow-auto border-t border-admin-border/70 p-3 font-mono text-[9px] leading-4 text-muted-foreground">
          {JSON.stringify({ events: story.events, receipts: story.receipts, conclusions: story.conclusions }, null, 2)}
        </pre>
      ) : null}
    </details>
  );
}

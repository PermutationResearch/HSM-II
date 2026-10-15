"use client";

import { useSyncExternalStore } from "react";
import {
  readVisualHtmlRendering,
  saveVisualHtmlRendering,
  subscribeVisualHtmlRendering,
} from "@/app/lib/visual-html-preference";

export function VisualHtmlPreferencePanel() {
  const enabled = useSyncExternalStore(subscribeVisualHtmlRendering, readVisualHtmlRendering, () => false);

  return (
    <section className="rounded-xl border border-border bg-card p-4" aria-labelledby="visual-html-heading">
      <p className="text-[13px] font-semibold text-foreground" id="visual-html-heading">Agent visualizations</p>
      <p className="mt-1 max-w-2xl text-[12px] leading-relaxed text-muted-foreground">
        Charts, tables, and timelines from agents always render; they are data checked against a fixed set of
        console components. HTML pages from agents are drawn as they stream with their scripts off, in a frame with
        no network access. Running their scripts runs agent-written code: still sandboxed with no network access and
        no access to this console, but a page can then navigate its own frame to an outside address, which could
        carry text from the reply with it. Leave this off unless you trust the agents in this workspace; you can
        still run a single page's scripts from the reply.
      </p>
      <label className="mt-3 flex items-center gap-2 text-[12px] font-medium text-foreground">
        <input
          type="checkbox"
          checked={enabled}
          onChange={(event) => saveVisualHtmlRendering(event.target.checked)}
          className="h-4 w-4 accent-[var(--primary)]"
        />
        Run scripts in HTML pages automatically
      </label>
    </section>
  );
}

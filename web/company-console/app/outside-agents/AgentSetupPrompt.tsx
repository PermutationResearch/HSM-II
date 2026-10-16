"use client";

import { useState } from "react";
import { agentSetupPrompt } from "@/app/lib/agent-setup-prompt";

const button = "rounded-lg border px-4 py-2 text-sm font-medium disabled:opacity-50";
const primary = `${button} bg-primary text-primary-foreground`;

export function AgentSetupPromptCard({ mcpUrl, consoleUrl }: { mcpUrl: string; consoleUrl: string }) {
  const [copied, setCopied] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);
  const [message, setMessage] = useState("");
  const prompt = agentSetupPrompt({ mcpUrl, consoleUrl });

  function copy() {
    if (!prompt) return;
    setMessage("");
    navigator.clipboard.writeText(prompt).then(() => setCopied(true)).catch(() => {
      setPreviewOpen(true);
      setMessage("Copying was blocked. Select the prompt below and copy it.");
    });
  }

  return <section className="grid gap-3 rounded-xl border p-5">
    <h2 className="font-semibold">Set up your coding agent</h2>
    {prompt ? <>
      <p className="text-sm text-muted-foreground">Paste this prompt into Claude Code, Codex, Cursor, or another coding agent. It installs the Company OS skill, adds your MCP server, and ends with a setup summary. Then restart the agent and approve its access here.</p>
      <button type="button" className={primary} onClick={copy}>{copied ? "Copied setup prompt" : "Copy setup prompt"}</button>
      {message && <p role="status" className="text-sm">{message}</p>}
      <details open={previewOpen} onToggle={(event) => setPreviewOpen(event.currentTarget.open)}>
        <summary className="cursor-pointer text-sm">Preview the prompt</summary>
        <pre className="mt-3 max-h-96 overflow-auto whitespace-pre-wrap rounded-lg bg-muted p-3 text-xs">{prompt}</pre>
      </details>
    </> : <p>Agent setup needs an HTTPS MCP URL. Ask your administrator to configure outside-agent access.</p>}
  </section>;
}

"use client";

import { useCallback, useEffect, useState } from "react";
import { isRecordValue, isStringValue, type JsonObject } from "@/app/lib/json-value";
import { AgentSetupPromptCard } from "./AgentSetupPrompt";
import { outsideAgentCallback, outsideAgentProjectIds, outsideAgentRequest, outsideAgentUuid, type OutsideAgentRequest } from "@/app/lib/outside-agent-consent";

const button = "rounded-lg border px-4 py-2 text-sm font-medium disabled:opacity-50";
const primary = `${button} bg-primary text-primary-foreground`;

export function OutsideAgentGrantCard({ grant, busy, onRevoke }: { grant: JsonObject; busy: boolean; onRevoke(id: string): void }) {
  const id = isStringValue(grant.id) ? grant.id : "";
  const revoked = Boolean(grant.revoked_at);
  const inactive = grant.active === false;
  return <article className="flex flex-wrap items-center justify-between gap-3 rounded-xl border p-4">
    <div><h3 className="font-medium">{isStringValue(grant.client_name) ? grant.client_name : "Outside agent"}</h3><p className="text-sm text-muted-foreground">{revoked ? "Revoked · " : inactive ? "Inactive · " : ""}{grant.mode === "manage_chats" ? "Manage chats" : "Read only"} · {grant.project_ids === null ? "All projects" : Array.isArray(grant.project_ids) ? `${grant.project_ids.length} allowed projects` : "Project scope unavailable"}</p></div>
    {!revoked && !inactive && outsideAgentUuid(id) && <button type="button" className={button} disabled={busy} onClick={() => onRevoke(id)}>Revoke access</button>}
  </article>;
}

export default function OutsideAgents({ companyId, requestId }: { companyId: string; requestId?: string }) {
  const [preview, setPreview] = useState<OutsideAgentRequest | null>(null);
  const [inventory, setInventory] = useState<JsonObject | null>(null);
  const [state, setState] = useState<"loading" | "ready" | "busy" | "error" | "signin" | "done">("loading");
  const [message, setMessage] = useState("");
  const [mode, setMode] = useState<"read_only" | "manage_chats">("read_only");
  const [allProjects, setAllProjects] = useState(true);
  const [projects, setProjects] = useState("");
  const [copied, setCopied] = useState(false);
  const [consoleUrl, setConsoleUrl] = useState("");
  const query = new URLSearchParams({ company_id: companyId });
  if (requestId) query.set("request_id", requestId);
  const here = `/outside-agents${requestId ? "/authorize" : ""}?${query}`;

  const load = useCallback(async () => {
    if (!outsideAgentUuid(companyId) || (requestId !== undefined && !outsideAgentUuid(requestId))) {
      setState("error"); setMessage("This connection link is invalid. Start again from your MCP client or Company OS Desktop."); return;
    }
    setState("loading"); setMessage("");
    try {
      const params = new URLSearchParams({ company_id: companyId });
      if (requestId) params.set("request_id", requestId);
      const response = await fetch(`/api/outside-agents?${params}`, { cache: "no-store", credentials: "same-origin", signal: AbortSignal.timeout(20_000) });
      const raw: unknown = await response.json();
      const body = isRecordValue(raw) ? raw : {};
      if (response.status === 401) { setState("signin"); return; }
      if (!response.ok) throw new Error(response.status === 410 ? "This request has expired. Start connecting again in your MCP client." : isStringValue(body.error) ? body.error : "This request could not be loaded.");
      if (requestId) {
        const request = outsideAgentRequest(body);
        if (!request) throw new Error("Company OS returned an invalid authorization request.");
        setPreview(request);
        if (request.status !== "pending") { setState("done"); setMessage(`This request is ${request.status}. Start again in your MCP client if you still need access.`); return; }
      } else { setInventory(body); }
      setState("ready");
    } catch (error) {
      setState("error"); setMessage(error instanceof Error ? error.message : "Company OS could not be reached.");
    }
  }, [companyId, requestId]);

  useEffect(() => { void load(); }, [load]);
  useEffect(() => { setConsoleUrl(window.location.origin); }, []);

  async function mutate(payload: JsonObject): Promise<JsonObject> {
    const response = await fetch("/api/outside-agents", {
      method: "POST", cache: "no-store", credentials: "same-origin", headers: { "content-type": "application/json" },
      body: JSON.stringify({ company_id: companyId, ...payload }), signal: AbortSignal.timeout(35_000),
    });
    const raw: unknown = await response.json();
    const body = isRecordValue(raw) ? raw : {};
    if (response.status === 401) { setState("signin"); throw new Error("Sign in again on this device to continue."); }
    if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "Company OS could not confirm the change.");
    return body;
  }

  async function decide(decision: "approve" | "deny") {
    if (!preview || state !== "ready") return;
    const projectIds = allProjects ? null : [...new Set(projects.split(/[\n,]+/).map((id) => id.trim()).filter(Boolean))];
    if (!outsideAgentProjectIds(projectIds)) { setMessage("Use at most 100 project IDs, each up to 128 characters."); return; }
    setState("busy"); setMessage("");
    try {
      const body = await mutate({ request_id: preview.request_id, decision, mode, project_ids: projectIds });
      const redirect = outsideAgentCallback(preview, body.redirect_to, decision);
      if (!redirect) throw new Error("The callback could not be verified. Return to your MCP client.");
      setState("done"); setMessage(decision === "approve" ? "Access approved. Returning to your MCP client…" : "Access denied. Returning to your MCP client…");
      window.location.assign(redirect);
    } catch (error) {
      setState((current) => current === "signin" ? current : "error"); setMessage(error instanceof Error ? error.message : "The authorization result could not be confirmed.");
    }
  }

  async function revoke(id: string) {
    setState("busy"); setMessage("");
    try { await mutate({ action: "revoke", grant_id: id }); await load(); setMessage("Access revoked."); }
    catch (error) { setState((current) => current === "signin" ? current : "error"); setMessage(error instanceof Error ? error.message : "Revocation could not be confirmed."); }
  }

  const grants = Array.isArray(inventory?.grants) ? inventory.grants.filter(isRecordValue) : [];
  const requests = Array.isArray(inventory?.requests) ? inventory.requests.filter(isRecordValue) : [];
  const mcpUrl = isStringValue(inventory?.mcp_url) ? inventory.mcp_url : "";
  const busy = state === "loading" || state === "busy";

  return <main className="mx-auto flex min-h-screen max-w-2xl flex-col justify-center gap-6 px-6 py-12">
    <header>
      <p className="text-sm text-muted-foreground">Company OS · Outside agents</p>
      <h1 className="mt-2 font-serif text-4xl">{requestId ? "Approve a connection" : "Connect your agents"}</h1>
      <p className="mt-3 text-muted-foreground">{requestId ? "Choose what this agent can do with your desktop chats. You can revoke access at any time." : "Copy the setup prompt into your coding agent, then approve its connection here."}</p>
    </header>
    <div aria-live="polite" aria-busy={busy}>
      {state === "loading" && <p>Loading connection details…</p>}
      {message && <p role={state === "error" ? "alert" : "status"}>{message}</p>}
      {state === "signin" && <section className="grid gap-3 rounded-xl border p-5">
        <p>Sign in on this device with an authorized company owner or admin account to review access.</p>
        <a className={primary} href={`/operator-login?next=${encodeURIComponent(here)}`}>Sign in on this device</a>
      </section>}
    </div>
    {preview && <section className="grid gap-4 rounded-xl border p-5">
      <h2 className="text-xl font-semibold">{preview.client_name}</h2>
      <p className="text-sm text-muted-foreground">This name is supplied by the agent client. Check its ID and exact callback destination before approving access.</p>
      <dl className="grid gap-3 text-sm">
        {[ ["Agent ID", preview.client_id], ["Company", companyId], ["Desktop device", preview.device_id], ["Callback destination", preview.redirect_uri], ["MCP resource", preview.resource] ].map(([label, value]) => <div key={label}><dt className="text-muted-foreground">{label}</dt><dd className="mt-1 break-all font-mono text-xs">{value}</dd></div>)}
      </dl>
      {(state === "ready" || state === "busy") && <>
        <fieldset disabled={busy} className="grid gap-3 border-t pt-4">
          <legend className="pt-3 font-medium">Permissions</legend>
          <label className="flex gap-3"><input type="radio" name="mode" value="read_only" checked={mode === "read_only"} onChange={() => setMode("read_only")} /><span>Read only<span className="block text-sm text-muted-foreground">View projects, models, chats and messages.</span></span></label>
          <label className="flex gap-3"><input type="radio" name="mode" value="manage_chats" checked={mode === "manage_chats"} onChange={() => setMode("manage_chats")} /><span>Manage chats<span className="block text-sm text-muted-foreground">Also create chats, send messages and interrupt runs. Runs can execute local code and edit files in selected project workspaces through the sandboxed Codex harness. Approval requests still require your decision.</span></span></label>
          <label className="mt-2 flex gap-3"><input type="checkbox" checked={allProjects} onChange={(event) => setAllProjects(event.target.checked)} />Allow all projects on this desktop</label>
          {!allProjects && <label className="grid gap-2 text-sm">Allowed project IDs
            <textarea className="min-h-24 rounded-lg border bg-background p-3 font-mono" value={projects} onChange={(event) => setProjects(event.target.value)} maxLength={12900} aria-describedby="project-limit-help" placeholder="One project ID per line" />
            <span id="project-limit-help" className="text-muted-foreground">Enter project IDs separated by commas or new lines. Leave blank to allow no project operations.</span>
          </label>}
        </fieldset>
        <div className="flex flex-wrap gap-3 border-t pt-4">
          <button type="button" className={primary} disabled={busy} onClick={() => void decide("approve")}>{busy ? "Saving decision…" : "Approve access"}</button>
          <button type="button" className={button} disabled={busy} onClick={() => void decide("deny")}>Deny</button>
        </div>
      </>}
    </section>}
    {!requestId && inventory && <>
      {mcpUrl && consoleUrl && <AgentSetupPromptCard mcpUrl={mcpUrl} consoleUrl={consoleUrl} />}
      <section className="grid gap-3 rounded-xl border p-5">
        <h2 className="font-semibold">Your MCP URL</h2>
        {mcpUrl ? <><code className="break-all rounded-lg bg-muted p-3 text-sm">{mcpUrl}</code><button type="button" className={button} onClick={() => { void navigator.clipboard.writeText(mcpUrl).then(() => setCopied(true)).catch(() => setMessage("Select the MCP URL above and copy it.")); }}>{copied ? "Copied" : "Copy MCP URL"}</button></> : <p>The MCP URL is not configured. Ask your administrator to configure outside-agent access.</p>}
      </section>
      <section className="grid gap-3">
        <h2 className="text-xl font-semibold">Connected agents</h2>
        {grants.length === 0 && <p className="text-muted-foreground">No agents have access yet.</p>}
        {grants.map((grant) => <OutsideAgentGrantCard key={String(grant.id)} grant={grant} busy={busy} onRevoke={(id) => void revoke(id)} />)}
      </section>
      {requests.some((request) => request.status === "pending") && <section className="grid gap-3"><h2 className="text-xl font-semibold">Awaiting approval</h2>{requests.filter((request) => request.status === "pending" && outsideAgentUuid(request.request_id)).map((request) => <a key={String(request.request_id)} className={`${button} break-all`} href={`/outside-agents/authorize?${new URLSearchParams({ company_id: companyId, request_id: String(request.request_id) })}`}>Review {isStringValue(request.client_name) ? request.client_name : "agent"}</a>)}</section>}
    </>}
    {state === "error" && <button type="button" className={button} onClick={() => void load()}>Reload connection details</button>}
    <a className="text-sm underline" href={requestId ? `/outside-agents?${new URLSearchParams({ company_id: companyId })}` : "/workspace/start"}>{requestId ? "Manage connected agents" : "Open workspace"}</a>
  </main>;
}

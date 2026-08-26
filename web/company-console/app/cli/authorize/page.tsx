"use client";

import { useEffect, useMemo, useState } from "react";

import {
  cliCompanyOptions,
  jsonString,
  readJsonObjectBody,
  type CliCompanyOption,
} from "@/app/lib/cli-auth-contracts";

export default function CliAuthorizePage() {
  const [companies, setCompanies] = useState<CliCompanyOption[]>([]);
  const [companyId, setCompanyId] = useState("");
  const [message, setMessage] = useState("Checking your Company OS session…");
  const [ready, setReady] = useState(false);
  const query = useMemo(() => new URLSearchParams(globalThis.window?.location.search ?? ""), []);
  const scopes = (query.get("scopes") ?? "").split(" ").filter(Boolean);

  useEffect(() => {
    void (async () => {
      const operator = await fetch("/api/operator-session", { cache: "no-store" });
      if (!operator.ok) { setMessage("Sign in to Company OS Console first, then reopen this authorization link."); return; }
      const response = await fetch("/api/company/companies", { cache: "no-store" });
      const body = await readJsonObjectBody(response);
      const availableCompanies = cliCompanyOptions(body);
      if (!response.ok || availableCompanies.length === 0) { setMessage("No Company OS companies are available for this session."); return; }
      setCompanies(availableCompanies);
      const requested = query.get("company");
      const selected = availableCompanies.find((company) => company.id === requested || company.slug === requested) ?? availableCompanies[0];
      setCompanyId(selected.id);
      setMessage("");
      setReady(true);
    })();
  }, [query]);

  async function approve() {
    setReady(false);
    setMessage("Creating a scoped CLI session…");
    const activation = await fetch("/api/governance-session", { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ companyId }) });
    if (!activation.ok) { const body = await readJsonObjectBody(activation); setMessage(jsonString(body?.error) ?? "Could not activate the selected company session."); setReady(true); return; }
    const response = await fetch("/api/cli-auth/authorize", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        client_id: query.get("client_id"), state: query.get("state"), redirect_uri: query.get("redirect_uri"),
        code_challenge: query.get("code_challenge"), scopes,
      }),
    });
    const body = await readJsonObjectBody(response);
    const redirectTo = jsonString(body?.redirect_to);
    if (!response.ok || !redirectTo) { setMessage(jsonString(body?.error) ?? "CLI authorization failed."); setReady(true); return; }
    globalThis.window.location.assign(redirectTo);
  }

  return <main className="mx-auto flex min-h-screen max-w-xl flex-col justify-center gap-6 px-6 py-16">
    <div><p className="text-sm font-medium text-muted-foreground">Company OS CLI</p><h1 className="mt-2 text-3xl font-semibold">Authorize this terminal</h1><p className="mt-3 text-muted-foreground">A separate, revocable worker session will be created. Your Console cookies and operator credential never leave this browser.</p></div>
    {companies.length > 0 && <label className="grid gap-2 text-sm font-medium">Company<select className="rounded-lg border bg-background px-3 py-2" value={companyId} onChange={(event) => setCompanyId(event.target.value)}>{companies.map((company) => <option key={company.id} value={company.id}>{company.display_name} ({company.slug})</option>)}</select></label>}
    <section className="rounded-xl border p-4"><h2 className="font-medium">Requested scopes</h2><ul className="mt-3 grid gap-2 text-sm text-muted-foreground">{scopes.map((scope) => <li key={scope}><code>{scope}</code></li>)}</ul></section>
    {message && <p className="text-sm text-muted-foreground">{message}</p>}
    <button className="rounded-lg bg-primary px-4 py-3 font-medium text-primary-foreground disabled:opacity-50" disabled={!ready || !companyId || scopes.length === 0} onClick={() => void approve()}>Authorize Company OS CLI</button>
  </main>;
}

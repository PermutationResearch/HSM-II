"use client";

import { useEffect, useMemo, useState } from "react";

import {
  cliCompanyOptions,
  jsonString,
  jsonStringList,
  readJsonObjectBody,
  type CliCompanyOption,
} from "@/app/lib/cli-auth-contracts";

export default function CliDevicePage() {
  const [code, setCode] = useState("");
  const [companies, setCompanies] = useState<CliCompanyOption[]>([]);
  const [companyId, setCompanyId] = useState("");
  const [scopes, setScopes] = useState<string[]>([]);
  const [message, setMessage] = useState("Checking your Company OS session…");
  const [busy, setBusy] = useState(false);
  const query = useMemo(() => new URLSearchParams(globalThis.window?.location.search ?? ""), []);

  useEffect(() => {
    void (async () => {
      const operator = await fetch("/api/operator-session", { cache: "no-store" });
      if (!operator.ok) { setMessage("Sign in to Company OS Console before approving this terminal."); return; }
      const response = await fetch("/api/company/companies", { cache: "no-store" });
      const body = await readJsonObjectBody(response);
      const availableCompanies = cliCompanyOptions(body);
      if (!response.ok || availableCompanies.length === 0) { setMessage("No Company OS companies are available for this session."); return; }
      setCompanies(availableCompanies);
      const requested = query.get("company");
      const selected = availableCompanies.find((company) => company.id === requested || company.slug === requested) ?? availableCompanies[0];
      setCompanyId(selected.id);
      setMessage("Enter the code shown by `companyos login --device`.");
    })();
  }, [query]);

  async function reviewScopes() {
    setBusy(true);
    const response = await fetch(`/api/cli-auth/authorize?user_code=${encodeURIComponent(code.trim().toUpperCase())}`, { cache: "no-store" });
    const body = await readJsonObjectBody(response);
    const requestedScopes = jsonStringList(body?.scopes);
    if (!response.ok || requestedScopes.length === 0) {
      setMessage(jsonString(body?.error) ?? "Device code is invalid or expired.");
      setScopes([]);
    } else {
      setScopes(requestedScopes);
      setMessage("Review the requested scopes, then authorize this terminal.");
    }
    setBusy(false);
  }

  async function approve() {
    setBusy(true);
    const activation = await fetch("/api/governance-session", { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ companyId }) });
    if (!activation.ok) {
      const body = await readJsonObjectBody(activation);
      setMessage(jsonString(body?.error) ?? "Could not activate the selected company session.");
      setBusy(false);
      return;
    }
    const response = await fetch("/api/cli-auth/authorize", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ user_code: code.trim().toUpperCase() }) });
    const body = await readJsonObjectBody(response);
    setMessage(response.ok ? "CLI authorized. Return to your terminal." : jsonString(body?.error) ?? "Device authorization failed.");
    if (response.ok) setScopes([]);
    setBusy(false);
  }

  return <main className="mx-auto flex min-h-screen max-w-lg flex-col justify-center gap-6 px-6 py-16">
    <div><p className="text-sm font-medium text-muted-foreground">Company OS CLI</p><h1 className="mt-2 text-3xl font-semibold">Authorize a headless terminal</h1><p className="mt-3 text-muted-foreground">{message}</p></div>
    {companies.length > 0 && <label className="grid gap-2 text-sm font-medium">Company<select className="rounded-lg border bg-background px-3 py-2" value={companyId} onChange={(event) => setCompanyId(event.target.value)}>{companies.map((company) => <option key={company.id} value={company.id}>{company.display_name} ({company.slug})</option>)}</select></label>}
    <input className="rounded-lg border bg-background px-4 py-3 font-mono uppercase tracking-widest" value={code} onChange={(event) => { setCode(event.target.value); setScopes([]); }} placeholder="ABCD-EFGH" maxLength={9} />
    {scopes.length > 0 && <section className="rounded-xl border p-4"><h2 className="font-medium">Requested scopes</h2><ul className="mt-3 grid gap-2 text-sm text-muted-foreground">{scopes.map((scope) => <li key={scope}><code>{scope}</code></li>)}</ul></section>}
    <button className="rounded-lg bg-primary px-4 py-3 font-medium text-primary-foreground disabled:opacity-50" disabled={busy || !companyId || !/^[A-Z0-9_-]{4}-[A-Z0-9_-]{4}$/.test(code.toUpperCase())} onClick={() => void (scopes.length > 0 ? approve() : reviewScopes())}>{scopes.length > 0 ? "Authorize CLI" : "Review requested scopes"}</button>
  </main>;
}

"use client";

import { useCallback, useEffect, useState } from "react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { asArray, asObject } from "@/app/lib/runtime-contract";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

const PROVIDERS = [
  { key: "openrouter", label: "OpenRouter", envHint: "OPENROUTER_API_KEY" },
  { key: "openai", label: "OpenAI", envHint: "OPENAI_API_KEY" },
  { key: "anthropic", label: "Anthropic", envHint: "ANTHROPIC_API_KEY" },
  { key: "gemini", label: "Gemini", envHint: "GEMINI_API_KEY" },
  { key: "ollama", label: "Ollama (local)", envHint: "OLLAMA_HOST" },
] as const;

async function readJson(res: Response): Promise<JsonValue> {
  return res.json().catch(() => ({}));
}

export default function WorkspaceModelsPage() {
  const { apiBase, companyId } = useWorkspace();
  const [status, setStatus] = useState<JsonObject | null>(null);
  const [selected, setSelected] = useState("openrouter");
  const [apiKey, setApiKey] = useState("");
  const [model, setModel] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);

  const load = useCallback(async () => {
    if (!apiBase || !companyId) return;
    const res = await fetch(
      `${apiBase}/api/company/companies/${companyId}/models/status`,
      { headers: { Accept: "application/json" } },
    );
    const json = await readJson(res);
    if (res.ok) setStatus(asObject(json));
    else setMsg(String(asObject(json)?.error ?? res.statusText));
  }, [apiBase, companyId]);

  useEffect(() => {
    void load();
  }, [load]);

  const saveCredential = async () => {
    if (!apiBase || !companyId || !apiKey.trim()) return;
    setBusy(true);
    setMsg(null);
    try {
      const res = await fetch(`${apiBase}/api/company/companies/${companyId}/credentials`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          provider_key: selected,
          label: `${selected} (console)`,
          secret_value: apiKey.trim(),
        }),
      });
      const json = await readJson(res);
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      setApiKey("");
      setMsg(`Saved credential for ${selected}.`);
      await load();
    } catch (e) {
      setMsg(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const testConnection = async () => {
    if (!apiBase || !companyId) return;
    setBusy(true);
    setMsg(null);
    try {
      const res = await fetch(`${apiBase}/api/company/companies/${companyId}/models/test`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          provider_key: selected,
          model: model.trim() || undefined,
        }),
      });
      const json = await readJson(res);
      const o = asObject(json);
      if (o?.ok === true) {
        setMsg(`Connection OK — ${String(o.preview ?? "")}`);
      } else {
        setMsg(`Test failed: ${String(o?.error ?? "unknown")}`);
      }
    } catch (e) {
      setMsg(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  if (!companyId) {
    return <p className="pc-page-desc">Select a company in the header.</p>;
  }

  const runtime = asObject(status?.runtime);
  const worker = asObject(runtime?.worker);
  const chain = asArray(worker?.llm_providers).map(String);

  return (
    <div className="space-y-4">
      <div>
        <p className="pc-page-eyebrow">Settings</p>
        <h1 className="pc-page-title">Models</h1>
        <p className="pc-page-desc">
          Add provider keys per workspace (stored encrypted when{" "}
          <code className="text-xs">HSM_COMPANY_CREDENTIALS_KEY</code> is set). Test connections
          without editing repo <code className="text-xs">.env</code>.
        </p>
      </div>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">Runtime chain</CardTitle>
          <CardDescription>
            Active providers: {chain.length ? chain.join(" → ") : "loading…"}
          </CardDescription>
        </CardHeader>
        <CardContent className="text-sm text-muted-foreground">
          Default model:{" "}
          <span className="font-mono text-foreground">
            {String(worker?.default_llm_model ?? "—")}
          </span>
        </CardContent>
      </Card>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">Provider credentials</CardTitle>
          <CardDescription>Keys are workspace-scoped in Postgres</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <div className="flex flex-wrap gap-2">
            {PROVIDERS.map((p) => (
              <Button
                key={p.key}
                type="button"
                size="sm"
                variant={selected === p.key ? "default" : "outline"}
                onClick={() => setSelected(p.key)}
              >
                {p.label}
              </Button>
            ))}
          </div>
          <p className="text-xs text-muted-foreground">
            Env fallback: {PROVIDERS.find((p) => p.key === selected)?.envHint}
          </p>
          <Input
            type="password"
            placeholder="API key (not shown after save)"
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
          />
          <Input
            placeholder="Model override (optional, e.g. gpt-4o-mini)"
            value={model}
            onChange={(e) => setModel(e.target.value)}
            className="font-mono text-sm"
          />
          <div className="flex flex-wrap gap-2">
            <Button type="button" disabled={busy || !apiKey.trim()} onClick={() => void saveCredential()}>
              Save key
            </Button>
            <Button type="button" variant="secondary" disabled={busy} onClick={() => void testConnection()}>
              Test connection
            </Button>
          </div>
          {msg ? <p className="text-sm text-muted-foreground">{msg}</p> : null}
        </CardContent>
      </Card>
    </div>
  );
}

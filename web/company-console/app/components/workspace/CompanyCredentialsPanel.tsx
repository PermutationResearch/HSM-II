"use client";

import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import {
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  ExternalLink,
  KeyRound,
  Link2,
  Link2Off,
  Loader2,
  RefreshCw,
  X,
} from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import type { HsmCompanyCredential, HsmConnectorAccount } from "@/app/lib/hsm-api-types";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { readKnownValue } from "@/app/lib/known-value";
import { ConnectorBrandMark } from "@/app/components/workspace/ConnectorBrandMark";
import {
  useConnectorAccounts,
  useExecutorStatus,
} from "@/app/lib/hsm-queries";

// ── Provider catalogue ────────────────────────────────────────────────────────

type ProviderPreset = {
  key: string;
  label: string;
  envVar: string;
  description: string;
  category: string;
  authMode?: "api_key" | "oauth2"; // default api_key
  executorNamespace?: string;      // for oauth2 providers routed via Executor
  brandKey?: string;
  docsUrl?: string;
  logoText?: string;
};

export const PROVIDER_PRESETS: ProviderPreset[] = [
  // AI
  { key: "anthropic",        label: "Anthropic",          envVar: "ANTHROPIC_API_KEY",      description: "Claude — long-form agent work and structured operator flows.",                category: "AI",          docsUrl: "https://console.anthropic.com/settings/keys",    logoText: "AN" },
  { key: "openai",           label: "OpenAI",              envVar: "OPENAI_API_KEY",         description: "GPT models — reasoning, embeddings, and structured output.",                 category: "AI",          docsUrl: "https://platform.openai.com/api-keys",           logoText: "OA" },
  { key: "openrouter",       label: "OpenRouter",          envVar: "OPENROUTER_API_KEY",     description: "Unified LLM gateway — 200+ models including Gemini, Mistral, Qwen.",         category: "AI",          docsUrl: "https://openrouter.ai/keys",                     logoText: "OR" },
  { key: "xai",              label: "xAI",                 envVar: "XAI_API_KEY",            description: "Grok models with optional prompt-cache and thinking prefill.",               category: "AI",          docsUrl: "https://console.x.ai",                           logoText: "xAI" },
  // Dev
  { key: "github",           label: "GitHub",              envVar: "GITHUB_TOKEN",           description: "Repo, PR, issue, and CI automation.",                                        category: "Dev",         docsUrl: "https://github.com/settings/tokens",             logoText: "GH" },
  // Comms
  { key: "slack",            label: "Slack",               envVar: "SLACK_BOT_TOKEN",        description: "Notifications, triage, and operator escalations.",                           category: "Comms",       docsUrl: "https://api.slack.com/apps",                     logoText: "SL" },
  { key: "resend",           label: "Resend",              envVar: "RESEND_API_KEY",         description: "Transactional comms and outbound operator mail.",                            category: "Comms",       docsUrl: "https://resend.com/api-keys",                    logoText: "RS" },
  { key: "gmail",            label: "Gmail",               envVar: "GMAIL_OAUTH_TOKEN",      description: "Business inbox triage, draft replies, and owner-confirm send.",              category: "Comms",       authMode: "oauth2", executorNamespace: "google_gmail",       logoText: "GM" },
  { key: "microsoft_graph",  label: "Microsoft 365",       envVar: "M365_GRAPH_TOKEN",       description: "Outlook/Exchange inbox automation with human approval.",                     category: "Comms",       authMode: "oauth2", executorNamespace: "microsoft_mail",    logoText: "M3" },
  { key: "imap_smtp",        label: "IMAP / SMTP",         envVar: "IMAP_SMTP_PASSWORD",     description: "Generic business email mailbox for draft-first response handling.",          category: "Comms",                                                                  logoText: "IM" },
  // Knowledge
  { key: "notion",           label: "Notion",              envVar: "NOTION_API_KEY",         description: "Docs, wiki, CRM, and SOP sync.",                                             category: "Knowledge",   docsUrl: "https://www.notion.so/my-integrations",          logoText: "NO" },
  // PM
  { key: "linear",           label: "Linear",              envVar: "LINEAR_API_KEY",         description: "Roadmap, issue sync, and eng execution.",                                    category: "PM",          docsUrl: "https://linear.app/settings/api",                logoText: "LN" },
  // Productivity (Google Workspace — all OAuth via Executor)
  { key: "google_drive",     label: "Google Drive",        envVar: "GOOGLE_DRIVE_TOKEN",     description: "Files, folders, sharing, and document search.",                              category: "Productivity", authMode: "oauth2", executorNamespace: "google_drive",      logoText: "GD" },
  { key: "google_calendar",  label: "Google Calendar",     envVar: "GOOGLE_CALENDAR_TOKEN",  description: "Events, schedules, and meeting automation.",                                 category: "Productivity", authMode: "oauth2", executorNamespace: "google_calendar",   logoText: "GC" },
  { key: "google_sheets",    label: "Google Sheets",       envVar: "GOOGLE_SHEETS_TOKEN",    description: "Spreadsheet read/write, formula computation, and data export.",              category: "Productivity", authMode: "oauth2", executorNamespace: "google_sheets",     logoText: "GS" },
  { key: "google_docs",      label: "Google Docs",         envVar: "GOOGLE_DOCS_TOKEN",      description: "Document creation, editing, and export.",                                    category: "Productivity", authMode: "oauth2", executorNamespace: "google_docs",       logoText: "GO" },
  { key: "google_slides",    label: "Google Slides",       envVar: "GOOGLE_SLIDES_TOKEN",    description: "Presentation creation, editing, and export.",                                category: "Productivity", authMode: "oauth2", executorNamespace: "google_slides",     logoText: "GP" },
  // Growth
  { key: "google_ads",       label: "Google Ads",          envVar: "GOOGLE_ADS_API_KEY",     description: "Campaign retrieval and spend operations.",                                    category: "Growth",      authMode: "oauth2", executorNamespace: "google_ads",        logoText: "GA" },
  { key: "google_analytics", label: "Google Analytics",    envVar: "GOOGLE_ANALYTICS_TOKEN", description: "Traffic reports, conversion tracking, and audience insights.",               category: "Growth",      authMode: "oauth2", executorNamespace: "google_analytics",  logoText: "AN" },
  { key: "youtube",          label: "YouTube",             envVar: "YOUTUBE_API_KEY",        description: "Video metadata extraction and channel ops.",                                  category: "Growth",      authMode: "oauth2", executorNamespace: "google_youtube_data", logoText: "YT" },
  { key: "meta_ads",         label: "Meta Ads",            envVar: "META_ACCESS_TOKEN",      description: "Creative, campaign, and ad-account reporting.",                              category: "Growth",                                                                  logoText: "MA" },
  { key: "vimeo",            label: "Vimeo",               envVar: "VIMEO_ACCESS_TOKEN",     description: "Video library extraction and publishing workflows.",                          category: "Growth",      docsUrl: "https://developer.vimeo.com/apps",               logoText: "VI" },
  { key: "tiktok_ads",       label: "TikTok Ads",          envVar: "TIKTOK_ADS_TOKEN",       description: "Creative performance workflows and ads operations.",                         category: "Growth",                                                                  logoText: "TK" },
  // Finance
  { key: "stripe",           label: "Stripe",              envVar: "STRIPE_SECRET_KEY",      description: "Revenue, subscriptions, refunds, and payment ops.",                         category: "Finance",     docsUrl: "https://dashboard.stripe.com/apikeys",           logoText: "ST" },
  // Research
  { key: "tavily",           label: "Tavily",              envVar: "TAVILY_API_KEY",         description: "Search + web retrieval for external intelligence.",                          category: "Research",    docsUrl: "https://app.tavily.com",                         logoText: "TV" },
  { key: "firecrawl",        label: "Firecrawl",           envVar: "FIRECRAWL_API_KEY",      description: "Web extraction for market and competitor research.",                         category: "Research",    docsUrl: "https://www.firecrawl.dev/app/api-keys",         logoText: "FC" },
  { key: "browserbase",      label: "Browserbase",         envVar: "BROWSERBASE_API_KEY",    description: "Cloud browser automation sessions.",                                         category: "Research",                                                                logoText: "BB" },
  { key: "browser_use",      label: "Browser Use",         envVar: "BROWSER_USE_API_KEY",    description: "High-level browser task provider for managed cloud browsing.",               category: "Research",                                                                logoText: "BU" },
];

const CATEGORIES = ["All", "AI", "Dev", "Comms", "Knowledge", "PM", "Productivity", "Growth", "Finance", "Research"] as const;

function executorNamespaceAliases(namespace: string): readonly string[] {
  switch (namespace) {
    case "google_gmail":
      return ["google_gmail", "gmail_api", "gmail"];
    case "google_youtube_data":
      return ["google_youtube_data", "youtube_data", "youtube"];
    case "microsoft_mail":
      return ["microsoft_mail", "microsoft_graph", "outlook_mail", "microsoft"];
    default:
      return [namespace];
  }
}

// ── Category colour accents ───────────────────────────────────────────────────

const CATEGORY_COLOR = {
  AI:           "bg-violet-500/15 text-violet-300 border-violet-500/30",
  Dev:          "bg-sky-500/15 text-sky-300 border-sky-500/30",
  Comms:        "bg-blue-500/15 text-blue-300 border-blue-500/30",
  Knowledge:    "bg-amber-500/15 text-amber-300 border-amber-500/30",
  PM:           "bg-emerald-500/15 text-emerald-300 border-emerald-500/30",
  Productivity: "bg-cyan-500/15 text-cyan-300 border-cyan-500/30",
  Growth:       "bg-pink-500/15 text-pink-300 border-pink-500/30",
  Finance:      "bg-teal-500/15 text-teal-300 border-teal-500/30",
  Research:     "bg-orange-500/15 text-orange-300 border-orange-500/30",
} satisfies Record<string, string>;

// ── OAuth / Executor drawer ───────────────────────────────────────────────────

function OAuthConnectorDrawer({
  provider,
  account,
  apiBase,
  companyId,
  onClose,
}: {
  provider: ProviderPreset;
  account: HsmConnectorAccount | null;
  apiBase: string;
  companyId: string;
  onClose: () => void;
}) {
  const qc = useQueryClient();
  const { data: executorStatus, isLoading: statusLoading } = useExecutorStatus(apiBase);
  const [syncDone, setSyncDone] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [connectError, setConnectError] = useState<string | null>(null);

  const sync = useMutation({
    mutationFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/connectors/executor/sync`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            sync_tools: true,
            namespaces: provider.executorNamespace ? [provider.executorNamespace] : [],
          }),
        },
      );
      // SAFETY: credential synchronization reports failures through the documented optional error envelope.
      const j = (await r.json().catch(() => ({}))) as { error?: string };
      if (!r.ok) throw new Error(j.error ?? `${r.status}`);
    },
    onSuccess: () => {
      setSyncDone(true);
      void qc.invalidateQueries({ queryKey: ["hsm", "connector-accounts", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "connectors", apiBase, companyId] });
    },
  });

  async function openExecutor() {
    const ns = provider.executorNamespace ?? "";
    const url = companyOsUrl(
      apiBase,
      `/api/company/connectors/executor/connect-url${ns ? `?namespace=${encodeURIComponent(ns)}` : ""}`,
    );
    setConnecting(true);
    setConnectError(null);
    try {
      const response = await fetch(url);
      // SAFETY: the Executor handoff endpoint exposes only this documented optional JSON envelope.
      const result = (await response.json().catch(() => ({}))) as {
        connect_url?: string;
        error?: string;
      };
      if (!response.ok) throw new Error(result.error ?? `Company OS returned HTTP ${response.status}`);
      if (!result.connect_url) throw new Error("Company OS returned no Executor connect URL");
      window.open(result.connect_url, "_blank", "noopener,noreferrer");
    } catch (error) {
      setConnectError(error instanceof Error ? error.message : "Executor handoff failed");
    } finally {
      setConnecting(false);
    }
  }

  const connected = !!account || syncDone;

  return (
    <div className="mt-3 rounded-xl border border-admin-border bg-black/20 p-4 space-y-3">
      {/* Header */}
      <div className="flex items-center justify-between gap-2">
        <div>
          <p className="text-sm font-semibold text-foreground">{provider.label}</p>
          <p className="text-[10px] text-muted-foreground mt-0.5">OAuth 2.0 — managed via Executor</p>
        </div>
        <button type="button" onClick={onClose} className="rounded-md p-1 hover:bg-white/5 text-muted-foreground">
          <X className="h-4 w-4" />
        </button>
      </div>

      {/* Connected state */}
      {connected && (
        <div className="rounded-lg border border-emerald-500/25 bg-emerald-500/10 px-3 py-2 flex items-center gap-2">
          <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400 shrink-0" />
          <p className="text-[11px] text-emerald-300">
            {account?.account_label ?? provider.label} connected via Executor
          </p>
        </div>
      )}

      {statusLoading ? (
        <div className="flex items-center gap-2 text-[11px] text-muted-foreground py-2">
          <Loader2 className="h-3.5 w-3.5 animate-spin" />
          Checking Executor…
        </div>
      ) : executorStatus?.running ? (
        /* Executor is running */
        <div className="space-y-2">
          <p className="text-[11px] text-muted-foreground">
            Executor is running at{" "}
            <code className="text-[10px] bg-white/5 px-1 rounded">{executorStatus.url}</code>
            {executorStatus.connected_sources && executorStatus.connected_sources.length > 0 && (
              <span className="ml-1">
                · {executorStatus.connected_sources.length} source
                {executorStatus.connected_sources.length !== 1 ? "s" : ""} connected
              </span>
            )}
          </p>
          <div className="flex flex-wrap gap-2">
            <Button size="sm" disabled={connecting} onClick={() => void openExecutor()}>
              {connecting ? (
                <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
              ) : (
                <ExternalLink className="mr-1.5 h-3.5 w-3.5" />
              )}
              {connecting ? "Opening Executor…" : `Connect ${provider.label} via Executor`}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={sync.isPending}
              onClick={() => sync.mutate()}
            >
              {sync.isPending ? (
                <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
              ) : (
                <RefreshCw className="mr-1.5 h-3.5 w-3.5" />
              )}
              {sync.isPending ? "Syncing…" : "Sync after connecting"}
            </Button>
          </div>
          <p className="text-[10px] text-muted-foreground">
            1. Click <strong>Connect via Executor</strong> → complete OAuth in the Executor tab.
            <br />
            2. Return here and click <strong>Sync</strong> to import the connection.
          </p>
        </div>
      ) : (
        /* Executor not running */
        <div className="rounded-lg border border-amber-500/25 bg-amber-500/10 px-3 py-3 space-y-2">
          <p className="text-[11px] text-amber-300 font-medium">Executor is not running</p>
          <p className="text-[10px] text-muted-foreground">
            Executor manages OAuth flows locally. Start it once — connected services become
            available without storing provider tokens in Company OS.
          </p>
          <div className="rounded bg-black/30 px-3 py-2 font-mono text-[10px] text-muted-foreground select-all">
            npm install -g executor && executor web
          </div>
          <p className="text-[10px] text-muted-foreground">
            Then open{" "}
            <a
              href="http://127.0.0.1:4788"
              target="_blank"
              rel="noopener noreferrer"
              className="text-primary underline-offset-2 hover:underline"
            >
              http://127.0.0.1:4788
            </a>{" "}
            and connect your {provider.label} account.
          </p>
        </div>
      )}

      {sync.isError && (
        <p className="text-[11px] text-destructive">
          {sync.error instanceof Error ? sync.error.message : "Sync failed"}
        </p>
      )}
      {connectError && <p className="text-[11px] text-destructive">{connectError}</p>}
      {syncDone && !sync.isError && (
        <p className="text-[11px] text-emerald-400">
          Synced — {provider.label} tools are now available to agents.
        </p>
      )}
    </div>
  );
}

// ── API-key drawer ────────────────────────────────────────────────────────────

function ApiKeyDrawer({
  provider,
  existing,
  apiBase,
  companyId,
  onClose,
}: {
  provider: ProviderPreset;
  existing: HsmCompanyCredential | null;
  apiBase: string;
  companyId: string;
  onClose: () => void;
}) {
  const qc = useQueryClient();
  const [secretValue, setSecretValue] = useState("");
  const [notes, setNotes] = useState(existing?.notes ?? "");

  const saveCredential = useMutation({
    mutationFn: async () => {
      if (!secretValue.trim()) throw new Error("API key required");
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/credentials`),
        {
          method: "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            provider_key: provider.key,
            label: provider.label,
            env_var: provider.envVar,
            secret_value: secretValue.trim(),
            notes: notes.trim() || undefined,
          }),
        },
      );
      // SAFETY: credential creation reports failures through the documented optional error envelope.
      const j = (await r.json().catch(() => ({}))) as { error?: string };
      if (!r.ok) throw new Error(j.error ?? `${r.status}`);
    },
    onSuccess: () => {
      setSecretValue("");
      void qc.invalidateQueries({ queryKey: ["hsm", "company-credentials", apiBase, companyId] });
      onClose();
    },
  });

  const deleteCredential = useMutation({
    mutationFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/credentials`),
        {
          method: "DELETE",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ provider_key: provider.key }),
        },
      );
      // SAFETY: credential deletion reports failures through the documented optional error envelope.
      const j = (await r.json().catch(() => ({}))) as { error?: string };
      if (!r.ok) throw new Error(j.error ?? `${r.status}`);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "company-credentials", apiBase, companyId] });
      onClose();
    },
  });

  return (
    <div className="mt-3 rounded-xl border border-admin-border bg-black/20 p-4 space-y-3">
      <div className="flex items-center justify-between gap-2">
        <div>
          <p className="text-sm font-semibold text-foreground">{provider.label}</p>
          <p className="font-mono text-[10px] text-muted-foreground mt-0.5">{provider.envVar}</p>
        </div>
        <button
          type="button"
          onClick={onClose}
          className="rounded-md p-1 hover:bg-white/5 text-muted-foreground"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      {existing && (
        <div className="rounded-lg border border-emerald-500/25 bg-emerald-500/10 px-3 py-2 flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400 shrink-0" />
            <p className="text-[11px] text-emerald-300">Connected · {existing.masked_preview}</p>
          </div>
          {existing.notes && (
            <p className="text-[10px] text-muted-foreground">{existing.notes}</p>
          )}
        </div>
      )}

      <Input
        className="h-9 border-admin-border bg-black/20 font-mono text-xs"
        placeholder={existing ? `Replace ${provider.label} key…` : `Paste ${provider.label} API key`}
        value={secretValue}
        type="password"
        autoComplete="off"
        onChange={(e) => setSecretValue(e.target.value)}
      />
      <Textarea
        className="min-h-16 border-admin-border bg-black/20 text-xs resize-none"
        placeholder="Notes (optional) — account, region, or owner"
        value={notes}
        onChange={(e) => setNotes(e.target.value)}
      />

      <div className="flex flex-wrap items-center gap-2">
        <Button
          size="sm"
          disabled={!secretValue.trim() || saveCredential.isPending}
          onClick={() => saveCredential.mutate()}
        >
          {saveCredential.isPending ? "Saving…" : existing ? "Update" : "Connect"}
        </Button>
        {existing && (
          <Button
            size="sm"
            variant="outline"
            disabled={deleteCredential.isPending}
            onClick={() => deleteCredential.mutate()}
            className="text-destructive border-destructive/40 hover:bg-destructive/10"
          >
            <Link2Off className="mr-1.5 h-3.5 w-3.5" />
            {deleteCredential.isPending ? "Disconnecting…" : "Disconnect"}
          </Button>
        )}
        {provider.docsUrl && (
          <a
            href={provider.docsUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="ml-auto text-[11px] text-muted-foreground underline-offset-2 hover:underline hover:text-foreground"
          >
            Get key ↗
          </a>
        )}
      </div>

      {saveCredential.isError && (
        <p className="text-[11px] text-destructive">
          {saveCredential.error instanceof Error ? saveCredential.error.message : "Save failed"}
        </p>
      )}
      {deleteCredential.isError && (
        <p className="text-[11px] text-destructive">
          {deleteCredential.error instanceof Error ? deleteCredential.error.message : "Disconnect failed"}
        </p>
      )}
    </div>
  );
}

// ── Connector card ────────────────────────────────────────────────────────────

function ConnectorCard({
  provider,
  credential,
  account,
  isOpen,
  onToggle,
  apiBase,
  companyId,
}: {
  provider: ProviderPreset;
  credential: HsmCompanyCredential | null;
  account: HsmConnectorAccount | null;
  isOpen: boolean;
  onToggle: () => void;
  apiBase: string;
  companyId: string;
}) {
  const isOAuth = provider.authMode === "oauth2";
  const connected = isOAuth ? !!account : !!credential;
  const catColor =
    readKnownValue(CATEGORY_COLOR, provider.category) ?? "bg-muted text-muted-foreground border-transparent";

  return (
    <div
      className={`rounded-2xl border transition-colors ${
        isOpen
          ? "border-primary/50 bg-primary/5"
          : connected
            ? "border-emerald-500/30 bg-emerald-500/5 hover:bg-emerald-500/10"
            : "border-admin-border bg-black/10 hover:bg-white/5"
      }`}
    >
      <button type="button" onClick={onToggle} className="w-full text-left px-4 py-3">
        <div className="flex items-center gap-3">
          <ConnectorBrandMark
            brandKey={provider.brandKey ?? provider.key}
            label={provider.label}
            size="sm"
            className={connected ? "border-emerald-500/40 bg-emerald-500/10" : "border-admin-border bg-white/5"}
          />

          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2 flex-wrap">
              <p className="text-sm font-medium text-foreground leading-none">{provider.label}</p>
              <span
                className={`rounded-full border px-1.5 py-0.5 text-[9px] font-medium uppercase tracking-wide ${catColor}`}
              >
                {provider.category}
              </span>
              {isOAuth && (
                <span className="rounded-full border border-blue-500/30 bg-blue-500/10 px-1.5 py-0.5 text-[9px] font-medium uppercase tracking-wide text-blue-300">
                  OAuth
                </span>
              )}
            </div>
            <p className="mt-1 text-[11px] leading-relaxed text-muted-foreground line-clamp-1">
              {provider.description}
            </p>
          </div>

          <div className="shrink-0 flex items-center gap-2">
            {connected ? (
              <CheckCircle2 className="h-4 w-4 text-emerald-400" />
            ) : (
              <KeyRound className="h-4 w-4 text-muted-foreground" />
            )}
            {isOpen ? (
              <ChevronUp className="h-3.5 w-3.5 text-muted-foreground" />
            ) : (
              <ChevronDown className="h-3.5 w-3.5 text-muted-foreground" />
            )}
          </div>
        </div>
      </button>

      {isOpen && (
        <div className="px-4 pb-4">
          {isOAuth ? (
            <OAuthConnectorDrawer
              provider={provider}
              account={account}
              apiBase={apiBase}
              companyId={companyId}
              onClose={onToggle}
            />
          ) : (
            <ApiKeyDrawer
              provider={provider}
              existing={credential}
              apiBase={apiBase}
              companyId={companyId}
              onClose={onToggle}
            />
          )}
        </div>
      )}
    </div>
  );
}

// ── Main panel ────────────────────────────────────────────────────────────────

export function CompanyCredentialsPanel({
  apiBase,
  companyId,
  credentials,
}: {
  apiBase: string;
  companyId: string;
  credentials: HsmCompanyCredential[];
}) {
  const [activeCategory, setActiveCategory] = useState<string>("All");
  const [openKey, setOpenKey] = useState<string | null>(null);
  const [search, setSearch] = useState("");

  const { data: accounts = [] } = useConnectorAccounts(apiBase, companyId);

  const apiKeyCount = credentials.length;
  const oauthCount = accounts.filter((a) => a.status === "active").length;
  const connectedCount = apiKeyCount + oauthCount;

  const filtered = PROVIDER_PRESETS.filter((p) => {
    const matchCategory = activeCategory === "All" || p.category === activeCategory;
    const matchSearch =
      !search ||
      p.label.toLowerCase().includes(search.toLowerCase()) ||
      p.envVar.toLowerCase().includes(search.toLowerCase()) ||
      p.description.toLowerCase().includes(search.toLowerCase());
    return matchCategory && matchSearch;
  });

  function toggleOpen(key: string) {
    setOpenKey((prev) => (prev === key ? null : key));
  }

  return (
    <div className="space-y-5">
      {/* Stats row */}
      <div className="flex flex-wrap items-center gap-3">
        <div className="flex items-center gap-2 rounded-xl border border-admin-border bg-black/10 px-3 py-2">
          <Link2 className="h-4 w-4 text-emerald-400" />
          <span className="text-sm font-medium text-foreground">{connectedCount}</span>
          <span className="text-xs text-muted-foreground">connected</span>
        </div>
        <div className="flex items-center gap-2 rounded-xl border border-admin-border bg-black/10 px-3 py-2">
          <KeyRound className="h-4 w-4 text-muted-foreground" />
          <span className="text-sm font-medium text-foreground">
            {PROVIDER_PRESETS.length - connectedCount}
          </span>
          <span className="text-xs text-muted-foreground">available</span>
        </div>
        {oauthCount > 0 && (
          <div className="flex items-center gap-2 rounded-xl border border-blue-500/25 bg-blue-500/10 px-3 py-2">
            <ExternalLink className="h-4 w-4 text-blue-400" />
            <span className="text-sm font-medium text-foreground">{oauthCount}</span>
            <span className="text-xs text-muted-foreground">via Executor</span>
          </div>
        )}
      </div>

      {/* Search + category filters */}
      <div className="space-y-3">
        <Input
          className="h-9 border-admin-border bg-black/20 text-xs"
          placeholder="Search connectors…"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
        />
        <div className="flex flex-wrap gap-1.5">
          {CATEGORIES.map((cat) => {
            const active = activeCategory === cat;
            const color = cat !== "All" ? CATEGORY_COLOR[cat] : "";
            return (
              <button
                key={cat}
                type="button"
                onClick={() => setActiveCategory(cat)}
                className={`rounded-full border px-3 py-1 text-xs font-medium transition-colors ${
                  active
                    ? cat === "All"
                      ? "border-primary bg-primary/15 text-primary"
                      : `${color} opacity-100`
                    : "border-admin-border text-muted-foreground hover:text-foreground hover:bg-white/5"
                }`}
              >
                {cat}
              </button>
            );
          })}
        </div>
      </div>

      {/* Connector grid */}
      {filtered.length === 0 ? (
        <p className="text-sm text-muted-foreground py-8 text-center">No connectors match.</p>
      ) : (
        <div className="grid gap-2 sm:grid-cols-2">
          {filtered.map((provider) => {
            const credential =
              credentials.find((c) => c.provider_key === provider.key) ?? null;
            const account =
              accounts.find(
                (a) =>
                  a.provider === provider.key ||
                  (provider.executorNamespace &&
                    executorNamespaceAliases(provider.executorNamespace).some(
                      (namespace) => a.account_ref === `executor:${namespace}`,
                    )),
              ) ?? null;
            return (
              <ConnectorCard
                key={provider.key}
                provider={provider}
                credential={credential}
                account={account}
                isOpen={openKey === provider.key}
                onToggle={() => toggleOpen(provider.key)}
                apiBase={apiBase}
                companyId={companyId}
              />
            );
          })}
        </div>
      )}
    </div>
  );
}

"use client";

import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ExternalLink, Newspaper, RefreshCw, Settings2 } from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";
import { WorkspaceMarkdownBody } from "@/app/components/console/WorkspaceMarkdownBody";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

const DEFAULT_FEED_URL = "https://alignednews.com/feed.xml";

type FeedPolicy = {
  feed_url: string;
  enabled: boolean;
  model_id: string | null;
  updated_by: string;
  updated_at: string;
};

type DigestSummary = {
  id: string;
  status: string;
  source_url: string;
  feed_title: string | null;
  fetched_item_count: number;
  title: string;
  model_id: string | null;
  created_at: string;
};

type DigestStory = {
  headline: string;
  handle: string;
  summary: string;
  url: string;
};

type DigestInnovation = {
  headline: string;
  company: string;
  why_it_matters: string;
  url: string;
};

type DigestFollow = {
  handle: string;
  reason: string;
};

type DigestDetail = DigestSummary & {
  lead_markdown: string;
  digest: {
    sections?: { heading: string; stories: DigestStory[] }[];
    innovations?: DigestInnovation[];
    direction_markdown?: string;
    noise?: string[];
    follow?: DigestFollow[];
  };
};

async function readError(r: Response, fallback: string): Promise<string> {
  try {
    const j = await r.json();
    return isRecordValue(j) && isStringValue(j.error) ? j.error : fallback;
  } catch {
    return fallback;
  }
}

function useNewsFeedPolicy(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "news-feed-policy", companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/news-feed-policy`);
      if (!r.ok) throw new Error(await readError(r, `news-feed-policy ${r.status}`));
      // SAFETY: the news-feed-policy endpoint owns this stable response envelope; only the declared configured/policy fields are consumed below.
      return (await r.json()) as { configured: boolean; policy: FeedPolicy | null };
    },
    enabled: !!companyId,
  });
}

function useNewsDigests(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "news-digests", companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/news-digests`);
      if (!r.ok) throw new Error(await readError(r, `news-digests ${r.status}`));
      // SAFETY: the news-digests endpoint owns this stable response envelope; the panel consumes only its declared digest rows.
      return (await r.json()) as { digests: DigestSummary[] };
    },
    enabled: !!companyId,
  });
}

function useNewsDigest(apiBase: string, companyId: string | null, digestId: string | null) {
  return useQuery({
    queryKey: ["hsm", "news-digest", companyId, digestId],
    queryFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/news-digests/${digestId}`,
      );
      if (!r.ok) throw new Error(await readError(r, `news-digest ${r.status}`));
      // SAFETY: the news-digest detail endpoint owns this stable response envelope; the selected digest is rendered through DigestDetailView.
      return (await r.json()) as { digest: DigestDetail };
    },
    enabled: !!companyId && !!digestId,
  });
}

function PolicyEditor({
  apiBase,
  companyId,
  policy,
}: {
  apiBase: string;
  companyId: string;
  policy: FeedPolicy | null;
}) {
  const queryClient = useQueryClient();
  const [feedUrl, setFeedUrl] = useState(policy?.feed_url ?? DEFAULT_FEED_URL);
  const [modelId, setModelId] = useState(policy?.model_id ?? "");
  const save = useMutation({
    mutationFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/news-feed-policy`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          feed_url: feedUrl.trim(),
          enabled: true,
          model_id: modelId.trim() || null,
        }),
      });
      if (!r.ok) throw new Error(await readError(r, `configure ${r.status}`));
      return r.json();
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ["hsm", "news-feed-policy", companyId] });
    },
  });

  return (
    <section className="bg-card border border-border rounded-xl p-4">
      <div className="flex items-center gap-2 mb-3">
        <Settings2 className="w-4 h-4 text-muted-foreground" />
        <h3 className="text-[13px] font-semibold text-foreground">Feed policy</h3>
        {!policy ? (
          <span className="text-[10px] text-amber-400">not configured — digests refuse to run</span>
        ) : null}
      </div>
      <div className="flex flex-col gap-2">
        <label className="text-[11px] text-muted-foreground">
          Feed URL
          <input
            value={feedUrl}
            onChange={(e) => setFeedUrl(e.target.value)}
            className="mt-1 w-full rounded-md border border-border bg-background px-2 py-1.5 text-[12px] text-foreground font-mono"
            placeholder={DEFAULT_FEED_URL}
          />
        </label>
        <label className="text-[11px] text-muted-foreground">
          Model id (optional pin; must match the adopted Company model)
          <input
            value={modelId}
            onChange={(e) => setModelId(e.target.value)}
            className="mt-1 w-full rounded-md border border-border bg-background px-2 py-1.5 text-[12px] text-foreground font-mono"
            placeholder="Leave blank to use the adopted Company model"
          />
        </label>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => save.mutate()}
            disabled={save.isPending || !feedUrl.trim()}
            className="rounded-md border border-border bg-muted px-3 py-1.5 text-[11px] text-foreground hover:bg-muted/70 disabled:opacity-50"
          >
            {save.isPending ? "Saving…" : "Save policy"}
          </button>
          {save.isError ? (
            <span className="text-[11px] text-red-400">{save.error?.message ?? "Save failed"}</span>
          ) : null}
          {save.isSuccess ? <span className="text-[11px] text-emerald-400">Saved</span> : null}
        </div>
      </div>
    </section>
  );
}

function DigestDetailView({ digest }: { digest: DigestDetail }) {
  const sections = digest.digest.sections ?? [];
  const innovations = digest.digest.innovations ?? [];
  const direction = digest.digest.direction_markdown ?? "";
  const noise = digest.digest.noise ?? [];
  const follow = digest.digest.follow ?? [];
  return (
    <div className="flex flex-col gap-4">
      <div>
        <h2 className="text-[15px] font-semibold text-foreground">{digest.title}</h2>
        <p className="text-[11px] text-muted-foreground mt-0.5">
          {new Date(digest.created_at).toLocaleString()} · {digest.fetched_item_count} items ·{" "}
          {digest.status === "fallback" ? (
            <span className="text-amber-400">mechanical fallback</span>
          ) : (
            <span className="text-emerald-400">synthesized</span>
          )}
          {digest.model_id ? <span className="font-mono"> · {digest.model_id}</span> : null}
        </p>
      </div>
      <WorkspaceMarkdownBody text={digest.lead_markdown} className="text-foreground" />
      {innovations.length > 0 ? (
        <section>
          <h3 className="text-[13px] font-semibold text-foreground mb-2">
            Real innovations &amp; deployments
          </h3>
          <ol className="space-y-2">
            {innovations.map((innovation, index) => (
              <li
                key={`${innovation.url}-${index}`}
                className="bg-background border border-border rounded-lg p-3"
              >
                <div className="flex items-start justify-between gap-2">
                  <span className="text-[12px] font-medium text-foreground">
                    <span className="text-muted-foreground mr-1.5">{index + 1}.</span>
                    {innovation.headline}
                  </span>
                  <a
                    href={innovation.url}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="shrink-0 text-muted-foreground hover:text-foreground"
                    title={innovation.url}
                  >
                    <ExternalLink className="w-3.5 h-3.5" />
                  </a>
                </div>
                <span className="inline-block mt-1 rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-foreground">
                  {innovation.company}
                </span>
                <p className="text-[11px] text-muted-foreground mt-1">
                  {innovation.why_it_matters}
                </p>
              </li>
            ))}
          </ol>
        </section>
      ) : null}
      {direction ? (
        <section>
          <h3 className="text-[13px] font-semibold text-foreground mb-2">
            Where this is going
          </h3>
          <WorkspaceMarkdownBody text={direction} className="text-foreground" />
        </section>
      ) : null}
      {noise.length > 0 ? (
        <section>
          <h3 className="text-[13px] font-semibold text-foreground mb-2">Ignore as noise</h3>
          <ul className="space-y-1">
            {noise.map((entry, index) => (
              <li key={index} className="text-[11px] text-muted-foreground">
                — {entry}
              </li>
            ))}
          </ul>
        </section>
      ) : null}
      {follow.length > 0 ? (
        <section>
          <h3 className="text-[13px] font-semibold text-foreground mb-2">Worth following</h3>
          <ul className="space-y-1.5">
            {follow.map((f) => (
              <li key={f.handle} className="text-[11px]">
                <span className="font-mono font-medium text-foreground">
                  {f.handle.startsWith("@") ? f.handle : `@${f.handle}`}
                </span>{" "}
                <span className="text-muted-foreground">— {f.reason}</span>
              </li>
            ))}
          </ul>
        </section>
      ) : null}
      {sections.map((section) => (
        <section key={section.heading}>
          <h3 className="text-[13px] font-semibold text-foreground mb-2">{section.heading}</h3>
          <ul className="space-y-2">
            {section.stories.map((story) => (
              <li
                key={`${story.handle}-${story.url}`}
                className="bg-background border border-border rounded-lg p-3"
              >
                <div className="flex items-start justify-between gap-2">
                  <span className="text-[12px] font-medium text-foreground">{story.headline}</span>
                  <a
                    href={story.url}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="shrink-0 text-muted-foreground hover:text-foreground"
                    title={story.url}
                  >
                    <ExternalLink className="w-3.5 h-3.5" />
                  </a>
                </div>
                <p className="text-[11px] text-muted-foreground mt-1">{story.summary}</p>
                <span className="text-[10px] text-muted-foreground font-mono">{story.handle}</span>
              </li>
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}

export function NewsDigestPanel() {
  const { companyId } = useWorkspace();
  const apiBase = getConsoleApiBase();
  const queryClient = useQueryClient();
  const policy = useNewsFeedPolicy(apiBase, companyId);
  const digests = useNewsDigests(apiBase, companyId);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const detail = useNewsDigest(apiBase, companyId, selectedId);

  const run = useMutation({
    mutationFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/news-digests`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: "{}",
      });
      if (!r.ok) throw new Error(await readError(r, `digest run ${r.status}`));
      // SAFETY: the news-digests mutation owns this stable response envelope; on success it always returns the created digest for selection.
      return (await r.json()) as { digest: DigestDetail };
    },
    onSuccess: (data) => {
      setSelectedId(data.digest.id);
      void queryClient.invalidateQueries({ queryKey: ["hsm", "news-digests", companyId] });
    },
  });

  if (!companyId) {
    return <div className="text-[12px] text-muted-foreground p-4">Select a company first.</div>;
  }

  const rows = digests.data?.digests ?? [];
  const selected = detail.data?.digest ?? null;

  return (
    <div className="flex flex-col gap-4">
      <PolicyEditor
        key={policy.data?.policy?.updated_at ?? "unconfigured"}
        apiBase={apiBase}
        companyId={companyId}
        policy={policy.data?.policy ?? null}
      />
      <section className="bg-card border border-border rounded-xl p-4">
        <div className="flex items-center gap-2 mb-3">
          <Newspaper className="w-4 h-4 text-sky-400" />
          <h3 className="text-[13px] font-semibold text-foreground">AI news digests</h3>
          <button
            type="button"
            onClick={() => run.mutate()}
            disabled={run.isPending || !policy.data?.configured}
            title={
              policy.data?.configured
                ? "Fetch the feed and synthesize a new digest now"
                : "Configure the feed policy first"
            }
            className="ml-auto flex items-center gap-1.5 rounded-md border border-border bg-muted px-3 py-1.5 text-[11px] text-foreground hover:bg-muted/70 disabled:opacity-50"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${run.isPending ? "animate-spin" : ""}`} />
            {run.isPending ? "Running…" : "Run digest now"}
          </button>
        </div>
        {run.isError ? (
          <p className="text-[11px] text-red-400 mb-2">{run.error?.message ?? "Digest run failed"}</p>
        ) : null}
        {rows.length === 0 ? (
          <p className="text-[11px] text-muted-foreground">No digests yet — run one.</p>
        ) : (
          <ul className="space-y-1.5 max-h-56 overflow-y-auto">
            {rows.map((d) => (
              <li key={d.id}>
                <button
                  type="button"
                  onClick={() => setSelectedId(d.id)}
                  className={`w-full text-left rounded-md px-2 py-1.5 text-[11px] border ${
                    selectedId === d.id
                      ? "border-border bg-muted text-foreground"
                      : "border-transparent text-foreground hover:bg-muted/50"
                  }`}
                >
                  <span className="font-medium">{d.title}</span>
                  <span className="text-muted-foreground ml-2">
                    {new Date(d.created_at).toLocaleString()} · {d.fetched_item_count} items
                    {d.status === "fallback" ? " · fallback" : ""}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>
      {selectedId ? (
        <section className="bg-card border border-border rounded-xl p-4">
          {detail.isLoading ? (
            <p className="text-[11px] text-muted-foreground">Loading digest…</p>
          ) : detail.isError ? (
            <p className="text-[11px] text-red-400">{detail.error?.message ?? "Digest detail failed"}</p>
          ) : selected ? (
            <DigestDetailView digest={selected} />
          ) : null}
        </section>
      ) : null}
    </div>
  );
}
